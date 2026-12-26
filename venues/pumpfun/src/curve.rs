//! **A curve, opened**: what its account said when it was written, or what
//! its frames say, ready to be quoted and built on. For a state that stands
//! its quotes read no account: what they read is worked out once
//! ([`Pool::work_out`]).

use std::sync::Arc;

use dad_token::address::{RENT_SYSVAR, TOKEN_2022_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::ceiling::{self, MintBytes};
use dad_token::rent::NoRate;
use dad_token::{account as token_account, compute, mint as token_mint, pda, rent};
use dad_venue::{
    Account, Accounts, Address, After, Candidate, Clock, Decline, Held, Info, JitCurve, JitRead,
    JitReads, Kept, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Reading, Refusal, Side,
    TokenAccount, Walk, Worked,
};

use crate::accounts::{BondingCurve, FeeClass, FeeConfig, Fees, Global};
use crate::price::{self, AfterCurve, Priced, Reserves, Trade};
use crate::program::{self, FEE_CONFIG, FEE_PROGRAM, GLOBAL, PROGRAM};
use crate::trade::{self, Amounts, V2Accounts};
use crate::INFO;

mod spot;

/// The length of the account the program keeps of a trader's volume.
pub const ACCUMULATOR_LEN: usize = 137;

/// **What each address the program derives for a trade burns beyond its
/// first try.** The program finds an address as the chain derives it,
/// from bump 255 down, and the runtime charges it 1,500 units for each
/// one tried. A trade derives several, some twice, and a leg counts each
/// from the bump of the derivation that gave the module the address
/// ([`beyond`]).
///
/// Every trade derives the account of the trader's volume, the curve's
/// own address and its token account of the coin, once each, and the
/// curve's token account of the quote, twice on a curve quoted in a
/// token. The first family derives the buyback wallet's token account of
/// the quote too, on a curve quoted in a token. The second family derives
/// besides the creator's vault and the coin's sharing config once each,
/// and the token accounts of the quote of the volume account, of the
/// creator's vault, of the buyback wallet and of the fee recipient, once
/// on a curve quoted in SOL and twice on one quoted in a token. The
/// trader's own token accounts are not derived.
const COMPUTE_UNITS_A_TRY: u32 = 1_500;

/// **What a trade is declared at besides those tries, its transfers and
/// the program's look through the quote's mint**, by its family, by
/// whether its curve is quoted in SOL or in a token, and by its
/// instruction: the program's own units and those of the programs it
/// calls that are not a token program (the fee program, its own event,
/// the System program's transfers of SOL), with every derived address
/// counted at its first try.
///
/// What the program burns moves with the numbers its arithmetic
/// handles, the curve's reserves, the coin's supply and the amounts, by
/// some nine hundred units between the smallest and the largest. Each
/// number is the most a trade of the kind burnt in a search made to
/// reach the largest of them, and a hundred units more. The search drew:
/// every recorded curve, written also as a curve of the other family and
/// as a mayhem coin or no more, three of them with the coin under SPL
/// Token and one with a transfer fee on its quote, its virtual reserves,
/// its supply and the size each at a thousand atoms, at 2^53 and at the
/// most a balance holds, and then drawn by their length in bits. And it
/// climbed: on the curve quoted in a token under Token-2022 of each
/// family, as a mayhem coin and with a fee on its quote, on the curve
/// quoted in SOL of each family and with the coin under SPL Token, and
/// on the one quoted in USDC of each family, each instruction from the
/// closest trade found so far, one or two of those four numbers changed
/// at a time and a state kept where the trade came as close or closer,
/// on states a chain can hold: the coin's supply at least what the
/// curve holds of it and what a sale sells; on a curve quoted in SOL,
/// its virtual SOL and a spend no more than 2^60 lamports, more than all
/// the SOL there is; on one quoted in a token, the quote's supply the
/// most a balance holds, and at least what the curve holds of it and a
/// spend. On the build deployed at slot 469,055,660 that was 7,784
/// trades of the grid and the drawing and 270,500 of the climb. The
/// build deployed at slot 474,715,515 burns some 1,100 to 1,500 units
/// more at those numbers, and the numbers are of its own search: on
/// each of those twelve curves and instructions, from the state the
/// climb before ended on, the grid and 216 states drawn, then a climb
/// of 2,000 steps from the closest and of 3,000 more: 166,732 trades,
/// the second climb finding none closer. The climbs found the trades
/// that burn the most where the grid's points do not land. It is the
/// highest measured, not the highest there is. The proofs of this
/// repository run that grid again each time, send the states the climb
/// ended on again, and hold every trade they run to its leg's number.
///
/// The most is a trade of a curve quoted in a token under Token-2022; one
/// quoted under SPL Token burns some five to six hundred and fifty units
/// less, and a coin under SPL Token some three hundred and fifty less.
///
/// The number is the trade's alone. A transaction carries the creation
/// of each token account the leg names, which burns compute also where
/// the account is there: that is the assembler's to count, creation by
/// creation (`dad_tx::budget::Creation`), and none of it is in these.
const FIRST_FAMILY_SOL_BUY_EXACT_IN_COMPUTE_UNITS: u32 = 45_757;
const FIRST_FAMILY_SOL_BUY_COMPUTE_UNITS: u32 = 44_414;
const FIRST_FAMILY_SOL_SELL_COMPUTE_UNITS: u32 = 41_755;
const FIRST_FAMILY_TOKEN_BUY_EXACT_IN_COMPUTE_UNITS: u32 = 54_120;
const FIRST_FAMILY_TOKEN_BUY_COMPUTE_UNITS: u32 = 52_891;
const FIRST_FAMILY_TOKEN_SELL_COMPUTE_UNITS: u32 = 52_312;
const SECOND_FAMILY_SOL_BUY_EXACT_IN_COMPUTE_UNITS: u32 = 75_571;
const SECOND_FAMILY_SOL_BUY_COMPUTE_UNITS: u32 = 74_241;
const SECOND_FAMILY_SOL_SELL_COMPUTE_UNITS: u32 = 63_280;
const SECOND_FAMILY_TOKEN_BUY_EXACT_IN_COMPUTE_UNITS: u32 = 89_830;
const SECOND_FAMILY_TOKEN_BUY_COMPUTE_UNITS: u32 = 88_613;
const SECOND_FAMILY_TOKEN_SELL_COMPUTE_UNITS: u32 = 85_284;

/// **The transfers of the quote a trade makes on a curve quoted in a
/// token, at the most**, by its family: what the trader pays or is paid,
/// and what the program sends on at once to the wallets it pays a fee
/// to. A trade moves the coin once. Each transfer is declared at what its
/// token program burns for the mint moved
/// ([`dad_token::compute::transfer_units`]) and what the runtime charges
/// the program for handing it the mint
/// ([`dad_token::compute::handed_units`]), which the curve reads off its
/// two mints when it is opened. A curve quoted in SOL moves its quote as
/// lamports, which is in the program's own number.
///
/// A transfer from or to a wallet's account, the trader's or the
/// recipient's, is declared besides at what such an account costs a call
/// of its token program at its costliest ([`compute::own_units`]): under
/// Token-2022 its owner can make room in it for every extension, switch
/// the guard against a program's call and a memo wanted on and off
/// again, in either order, approve itself its delegate and make itself
/// its close authority, and the most is [`compute::OWN_TO_UNITS`] to it
/// and [`compute::OWN_FROM_UNITS`] from it, and
/// [`compute::OWN_EXTENSION_UNITS`] more for each extension
/// of the mint that lets its accounts take a confidential state or
/// confidential fees; under SPL Token its delegate, from it. Once for the
/// account the trade takes from, where it is a token account, what the
/// last transfer from it burns more where it spends an allowance of
/// exactly what the trade takes and clears the delegate
/// ([`compute::cleared_units`]). And [`compute::OWN_READ_UNITS`] for each
/// of the wallets' accounts the program reads, whoever sends or
/// receives: the coin's, and the quote's on a curve quoted in a token.
/// The leg reads none of the wallets' accounts, so it counts them on
/// every such transfer: a buy moves the coin to the recipient and pays
/// every transfer of the quote from the trader's account, a sale moves
/// the coin from it and the quote once to the trader. Measured on the
/// trader's accounts at their costliest, each with the room and its
/// owner its close authority, the account the trade takes from with the
/// memo first and its delegate allowed exactly what the trade takes, the
/// one it pays into with the guard first and its delegate allowed all,
/// and with the two orders the other way round, at the states where each
/// kind comes closest to its number: on a curve quoted in SOL with its
/// coin under Token-2022, the accounts cost a buy 284 units more and a
/// sale 349, of the 298 and 363 declared; on one quoted in a token under
/// Token-2022, a buy of the first family 961, one of the second 1,617
/// and a sale 633, of the 987, 1,639 and 661 declared; with the coin
/// under SPL Token, a buy 13 and a sale 20, of the 29 and 36 declared.
/// Counted at 13 units an account read and nothing for the clearing, the
/// sale quoted in SOL is 10 units past what its leg declares for them
/// there (349 against 326 and 13), and the buy of the second family 18
/// (1,617 against 269, four times 326 and twice 13); before the close
/// authority was in the state, 3 and 4.
const FIRST_FAMILY_QUOTE_TRANSFERS: u32 = 2;
const SECOND_FAMILY_QUOTE_TRANSFERS: u32 = 4;

/// **What a trade of a mayhem coin quoted in a token burns less**: the
/// program moves its quote once less, and does less on the way. A leg of
/// such a curve declares one transfer of the quote less than its
/// family's, and these units less: by family and instruction, the most a
/// trade of a mayhem coin quoted in a token burnt in that search, the
/// drawing and the climb, under the most a trade of the same kind burnt
/// on a curve that is not one, that transfer apart; and the least of
/// those six, a sale of the second family. A mayhem coin quoted in SOL
/// burns some three hundred and fifty to two thousand two hundred units
/// less, which a leg does not count.
const MAYHEM_LESS_COMPUTE_UNITS: u32 = 2_700;

/// **What the program's own look through the quote's mint burns**: at
/// every trade it looks for a transfer fee among the extensions of a
/// quote under Token-2022, 23 units for each one it goes past
/// ([`dad_token::compute::fee_look`]), and where bytes follow the last
/// it stops on them. Where the mint carries a fee the program computes
/// it on the amounts of the trade: with a fee neither schedule of which
/// takes anything, the first number; with a schedule that names a rate,
/// the second, the most measured in the drawing of that search, which
/// is a buy's of a pinned spend, a pinned buy and a sale burning some
/// three hundred under it; where the climb ran on such a quote, its
/// trades came no closer than 497 units to their numbers. The module
/// quotes such a mint only while what it takes is nothing. The program
/// does not look through the coin's mint.
const QUOTE_LOOK_COMPUTE_UNITS: u32 = 23;
const QUOTE_LOOK_PAST_THE_LAST_COMPUTE_UNITS: u32 = 3;
const QUOTE_FEE_COMPUTE_UNITS: u32 = 116;
const QUOTE_FEE_RATE_COMPUTE_UNITS: u32 = 968;

/// **What a trade burns more where it brings the curve's account to its
/// rent**: the program moves what the account lacks from the trader, by
/// the System program, inside the trade, 1,975 units on every family;
/// and where the account is of an earlier length it extends it first, 10
/// units more at the most, measured on accounts cut to 115, 124, 141
/// and 166 bytes, the last the length of every curve before the
/// creation-slot tax. A leg the trader pays declares the first where the
/// curve lacks anything, and the second where its account is short or
/// not known.
const CURVE_RENT_COMPUTE_UNITS: u32 = 1_975;
const CURVE_EXTENSION_COMPUTE_UNITS: u32 = 10;

/// **What a trade burns more where it pays the creation-slot tax**: the
/// program works out the tax and its share of the fee. Measured at the
/// states the climbs ended on, each sent again in the coin's creation
/// slot by a wallet that is not its exempt creator, with the tax at 250
/// basis points: 192 to 205 units more than the same trade with none. A
/// leg declares it where its trade may be in the coin's creation slot:
/// the `Global`'s rate above zero and a slot no later than the coin's
/// creation slot ([`Creation`]), whoever trades.
const CREATION_SLOT_TAX_COMPUTE_UNITS: u32 = 205;

/// **What every other trade burns more while the tax is above zero**: the
/// program reads the curve's creation and the trader against it on every
/// trade where the `Global`'s rate is above zero, in the creation slot or
/// not, on a curve created before the tax too. Measured on every recorded
/// curve at 100 basis points, the rate on chain since 04-12, against the
/// same trades with the rate written to zero: 175 units more on each, at
/// the states the climbs ended on and at the largest numbers. Declared on
/// every trade outside the creation slot while the rate is above zero;
/// in it, [`CREATION_SLOT_TAX_COMPUTE_UNITS`], the most a trade there
/// burns, the exempt creator's included.
const TAX_RATE_COMPUTE_UNITS: u32 = 175;

/// **What the buy that takes a curve's last token burns more**: the
/// program completes the curve, and logs it. And a buy of the first
/// family on a coin that is not a mayhem one goes on past the curve, at
/// a pool's price, which burns more still. A leg declares the first where
/// its buy may take the curve's last token and the curve stops there, the
/// second where it may go on past. Measured on every recorded curve of
/// each family, a pinned buy of the curve's last tokens and buys of a
/// spend from what those cost to the most a wallet holds, over a small buy
/// of the same curve: completing burns 5,634 to 5,654 units more, going on
/// past 17,670 to 17,868, which is declared with a hundred units more (on
/// the cases recorded again on 05-12, 5,633 to 5,652 and 17,661 to
/// 17,875).
const COMPLETION_COMPUTE_UNITS: u32 = 5_654;
const PAST_THE_CURVE_COMPUTE_UNITS: u32 = 17_968;

/// **What the creation of the trader's volume accumulator is declared at
/// besides the tries of its address**, which the program derives once
/// more for it: where nothing is at the address, and where lamports are
/// that somebody sent there, which the program then tops up, allocates
/// and assigns.
///
/// Measured on the program's own instruction, at the top level: 15,578
/// units where the trader pays for it and 15,757 where another wallet
/// does; with lamports at the address 19,132 and 19,311 where they are
/// short of the account's rent, and 17,154 and 17,333 where they cover
/// it. Each number is the highest of its kind. The second is also what a
/// leg declares where the caller does not hold the account: the trade
/// then creates it itself if it is missing, which burns 2,958 or 6,508
/// units more, less than either. On an account that is there the
/// instruction changes nothing and burns 12,814 at the most.
const ACCUMULATOR_CREATION_COMPUTE_UNITS: u32 = 15_757;
const ACCUMULATOR_CREATION_FUNDED_COMPUTE_UNITS: u32 = 19_311;

/// What the System program's transfer is declared at, where the payer
/// sends the curve what it lacks of its rent.
const RENT_TRANSFER_COMPUTE_UNITS: u32 = 150;

/// **How many addresses a program tries beyond the first on its way to
/// one of `bump`**: none at bump 255, eight at 247.
const fn beyond(bump: u8) -> u32 {
    255 - bump as u32
}

/// **What the two mints of a curve make a trade burn**, read off them
/// when the curve is opened: a transfer of the coin and one of the quote,
/// each in its token program and for the mint handed to it, and the
/// program's own look through the quote's mint. A curve quoted in SOL
/// moves no token of its quote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MintUnits {
    base_transfer: u32,
    quote_transfer: u32,
    quote_look: u32,
    /// What a transfer of each mint to a wallet's account and from one is
    /// declared at more, for what an owner can give its own account of
    /// the mint ([`compute::own_units`]): nothing for a quote in SOL.
    base_to_a_wallet: u32,
    base_from_a_wallet: u32,
    quote_to_a_wallet: u32,
    quote_from_a_wallet: u32,
}

impl MintUnits {
    /// The units of `base` and `quote`, from their mints' accounts: the
    /// quote's is `None` on a curve quoted in SOL.
    pub(crate) fn of(
        base: &Side,
        base_mint: &Account,
        quote: &Side,
        quote_mint: Option<&Account>,
    ) -> Result<MintUnits, Refusal> {
        let (quote_transfer, quote_look, quote_to_a_wallet, quote_from_a_wallet) = match quote_mint
        {
            Some(mint) if !quote.native => (
                transfer_of(quote, &mint.data)?,
                look_through(quote, &mint.data)?,
                wallets_of(quote, &mint.data, false)?,
                wallets_of(quote, &mint.data, true)?,
            ),
            _ => (0, 0, 0, 0),
        };
        Ok(MintUnits {
            base_transfer: transfer_of(base, &base_mint.data)?,
            quote_transfer,
            quote_look,
            base_to_a_wallet: wallets_of(base, &base_mint.data, false)?,
            base_from_a_wallet: wallets_of(base, &base_mint.data, true)?,
            quote_to_a_wallet,
            quote_from_a_wallet,
        })
    }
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

/// A curve, opened.
#[derive(Debug, Clone)]
pub struct Curve {
    key: Address,
    base: Side,
    quote: Side,
    /// The zero key on a curve with no creator.
    creator: Address,
    cashback: bool,
    mayhem: bool,
    creator_rate: CreatorRate,
    /// When a trade of the curve pays the creation-slot tax.
    creation: Creation,
    reserves: Reserves,
    rent: RentOf,
    /// The curve's token account of its mint.
    vault: Address,
    /// The bumps of the curve's own address and of that token account's:
    /// the program derives both at every trade, each in as many tries
    /// beyond the first as its bump is under 255.
    curve_bump: u8,
    vault_bump: u8,
    /// The curve's own addresses its trades name, derived once for its
    /// state ([`Own`]).
    own: Own,
    /// What the curve's two mints make a trade burn, read off them when
    /// the curve was opened from its account; `None` for a curve opened
    /// from its frames, whose leg reads them.
    mints: Option<MintUnits>,
    /// Where that account's balance comes from.
    vault_balance: VaultBalance,
    /// The tokens the swaps applied to this curve ([`Pool::quote_after`])
    /// moved into that account, or out of it when negative: what the caller
    /// holds of the account does not have them yet.
    vault_change: i128,
    /// What its quotes read, where the caller's accounts stand.
    worked: Worked<Read>,
}

/// **The curve's own addresses its trades name**, each with its bump,
/// derived when it is opened and carried to its next state where what
/// they are derived from is the same ([`Pool::reopen`]): its leg derives
/// none of them. `None` where no bump gives an address, which the leg
/// declines as it declines any address of the trade it cannot derive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Own {
    /// The curve's token account of its quote.
    quote: Option<(Address, u8)>,
    /// What a V2 trade names, on a coin that pays cashback: nothing on any
    /// other coin, which trades V3.
    v2: Option<V2Own>,
}

/// The curve's own addresses a V2 trade names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct V2Own {
    /// Where the creator's fees go, by the creator.
    creator_vault: Option<(Address, u8)>,
    /// How the coin shares them, by the mint.
    sharing_config: Option<(Address, u8)>,
    /// That vault's token account of the quote.
    creator_vault_quote: Option<(Address, u8)>,
}

impl Own {
    /// The addresses of `curve`, the ones `kept` (the same curve at an
    /// earlier state) derived from the same keys taken from it.
    fn of(curve: &Curve, kept: Option<&Curve>) -> Own {
        let kept = kept.filter(|kept| kept.key == curve.key && kept.base.mint == curve.base.mint);
        let same_quote = kept.filter(|kept| kept.quote == curve.quote);
        let quote = match same_quote {
            Some(kept) => kept.own.quote,
            None => pda::ata_with_bump(&curve.key, &curve.quote.token_program, &curve.quote.mint),
        };
        let v2 = (!curve.trades_v3()).then(|| {
            let earlier = kept.and_then(|kept| kept.own.v2);
            let by_creator = earlier.filter(|_| kept.is_some_and(|k| k.creator == curve.creator));
            let creator_vault = match by_creator {
                Some(earlier) => earlier.creator_vault,
                None => program::creator_vault_with_bump(&curve.creator),
            };
            let creator_vault_quote = match by_creator.filter(|_| same_quote.is_some()) {
                Some(earlier) => earlier.creator_vault_quote,
                None => creator_vault.and_then(|(vault, _)| {
                    pda::ata_with_bump(&vault, &curve.quote.token_program, &curve.quote.mint)
                }),
            };
            V2Own {
                creator_vault,
                sharing_config: match earlier {
                    Some(earlier) => earlier.sharing_config,
                    None => program::sharing_config_with_bump(&curve.base.mint),
                },
                creator_vault_quote,
            }
        });
        Own { quote, v2 }
    }
}

/// **What a curve's quotes read**, each as it is refused.
#[derive(Debug, Clone)]
struct Read {
    /// Whether the quote's mint moves whole.
    moves: Result<(), Refusal>,
    fees: Result<Fees, Refusal>,
    /// The creation-slot tax, which a quote reads where its trade may pay
    /// it.
    tax: Result<u64, Refusal>,
    /// When a trade pays it, as the curve or the caller's copy of its
    /// account says.
    creation: Creation,
    /// What the curve's token account holds, where a buy that goes on past
    /// the curve reads it.
    vault: Result<u64, Refusal>,
    /// What the migration keeps of the quote, where that buy reads it.
    migration_fee: Result<u64, Refusal>,
}

/// **Where a curve's own creator rate comes from.** A curve can charge a
/// creator rate of its own instead of the fee program's. Its account
/// states it, and so does its creation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreatorRate {
    /// The rate as the curve's account or its creation states it, in basis
    /// points; 0 for none of its own.
    Known(u64),
    /// What the curve's last trade was charged, for a caller that holds
    /// neither: the creator's rate, with the cashback's on a coin that pays
    /// cashback, next to the protocol's.
    ///
    /// It is evidence, read against the fee program's row as the caller
    /// holds it now. A trade charged the row's protocol rate was charged
    /// from this row: its creator rate is the row's, or the curve's own
    /// where it differs. A trade charged another protocol rate was charged
    /// from another row, and says nothing of the curve: the quote names the
    /// curve's account instead of a number. A trade in the coin's creation
    /// slot that paid the tax was charged the row's protocol rate and the
    /// tax together, where the caller's `Global` states a tax above zero:
    /// it was charged from this row too.
    ///
    /// One case it cannot see: the row's creator rate changed since that
    /// trade and its protocol rate did not. The old rate then reads as the
    /// curve's own until the curve trades again. A caller that cannot
    /// accept that follows the fee program's config, and drops what trades
    /// before a change said.
    Charged { protocol_bps: u64, creator_bps: u64 },
}

/// **When a trade of a curve pays the creation-slot tax.** The program
/// adds `Global::block0_tax_bps` to the protocol's rate on a trade at a
/// slot no later than the one the coin was created in, buying or selling,
/// by any wallet but the curve's exempt creator. From the next slot on a
/// trade is charged as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Creation {
    /// As the curve's account states it: the slot of the coin's creation
    /// and its exempt creator. An account of an earlier length says 0 and
    /// the zero key: its curve was created before the tax, and no trade
    /// of it pays the tax.
    Known { slot: u64, exempt: Address },
    /// Not known: a curve opened from its frames, which do not carry it.
    /// The two never change once the curve is created, and are read off
    /// the caller's copy of the curve's account, of any moment, where it
    /// holds one. Where it does not, its trades are quoted with the tax,
    /// the most they can be charged, while the rate is above zero.
    Unknown,
}

impl Creation {
    /// What the caller's copy of the account at `key` says, where this is
    /// [`Creation::Unknown`]: the creation a curve of any moment has.
    fn of(self, key: &Address, accounts: &dyn Accounts) -> Creation {
        if self != Creation::Unknown {
            return self;
        }
        match accounts.get(key) {
            Held::Present(account) if account.owner == PROGRAM => {
                BondingCurve::decode(&account.data).map_or(Creation::Unknown, |state| {
                    Creation::Known {
                        slot: state.created_at_slot,
                        exempt: state.tax_exempt_creator,
                    }
                })
            }
            _ => Creation::Unknown,
        }
    }

    /// Whether a trade at `clock`'s slot by `trader`, where it is known,
    /// may pay the tax. A quote of no wallet may be the trade of any.
    fn may_tax(self, clock: &Clock, trader: Option<&Address>) -> bool {
        self.ever()
            && match self {
                Creation::Known { slot, exempt } => clock.slot <= slot && trader != Some(&exempt),
                Creation::Unknown => true,
            }
    }

    /// Whether a trade of the curve may pay the tax at any slot: not on a
    /// curve created before it, whose account says 0.
    fn ever(self) -> bool {
        !matches!(self, Creation::Known { slot: 0, .. })
    }
}

/// Where the balance of a curve's token account comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VaultBalance {
    /// From what the caller holds of the account, at every quote: a curve
    /// opened from its account.
    Read,
    /// From the state the curve was opened from, which is of one moment
    /// with its reserves: a frame's. `None` where the frame does not carry
    /// it: the caller's own copy of the account is of another moment, and
    /// is not read in its place.
    Stated(Option<u64>),
}

/// What a curve's rent is computed on.
#[derive(Debug, Clone, Copy)]
pub(crate) enum RentOf {
    /// The account as it was opened: its lamports, its length, and the fees
    /// it held for sweeping.
    Opened {
        lamports: u64,
        data_len: usize,
        held_fees: u64,
    },
    /// A curve opened without its account (from a frame): what its account
    /// holds is not known, and a trade is budgeted the whole rent of the
    /// account.
    Unknown,
    /// The curve a swap leaves ([`Pool::quote_after`]) where its account
    /// held what the curve owed: that trade brought the account to its
    /// rent, and the next one finds nothing missing.
    Settled,
    /// The curve a swap leaves where its account held less than the curve
    /// owed, by `short`: an account of `data_len` bytes that had none of
    /// its rent, and lacked that rent and `short`. No trade's own lamports
    /// change `short`: what a trade adds to the account it adds to what
    /// the curve owes. Each of the `swaps` applied since took the rent
    /// whole, or what was left to take.
    Behind {
        short: u64,
        data_len: usize,
        swaps: u32,
    },
}

impl RentOf {
    /// What a swap leaves of an account that held `lamports`, of a curve
    /// that owed `owed` on it: settled, or behind by what it held less.
    fn after_a_swap(lamports: u64, data_len: usize, owed: u64) -> RentOf {
        match owed.checked_sub(lamports) {
            Some(short) if short > 0 => RentOf::Behind {
                short,
                data_len,
                swaps: 1,
            },
            _ => RentOf::Settled,
        }
    }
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
    /// Not held. The leg runs the program's creation first, by the
    /// payer: where the account is there already it creates nothing and
    /// takes nothing. A caller that builds for a wallet reads it
    /// ([`Pool::trader_reads`]).
    Unknown,
}

/// What a curve is opened from, account or frame.
pub(crate) struct Opening {
    pub key: Address,
    pub mint: Address,
    pub base_token_program: Address,
    /// The zero key on a curve quoted in SOL.
    pub quote_mint: Address,
    pub quote_token_program: Address,
    /// The zero key on a curve with no creator.
    pub creator: Address,
    pub cashback: bool,
    pub mayhem: bool,
    pub creator_rate: CreatorRate,
    pub creation: Creation,
    pub reserves: Reserves,
    pub rent: RentOf,
    pub vault_balance: VaultBalance,
    /// The bump of the curve's own address.
    pub curve_bump: u8,
    /// What the two mints make a trade burn, where they were read.
    pub mints: Option<MintUnits>,
}

impl Curve {
    pub(crate) fn open(from: Opening) -> Result<Curve, Refusal> {
        Curve::open_kept(from, None)
    }

    /// [`Curve::open`], with what `kept`, the same curve at an earlier
    /// state, derived from the same keys: those are not derived again.
    fn open_kept(from: Opening, kept: Option<&Curve>) -> Result<Curve, Refusal> {
        let quote_mint = if from.quote_mint == Address::default() {
            WRAPPED_SOL_MINT
        } else {
            from.quote_mint
        };
        let same_vault = kept.filter(|kept| {
            (kept.key, kept.base.mint, kept.base.token_program)
                == (from.key, from.mint, from.base_token_program)
        });
        let (vault, vault_bump) = match same_vault {
            Some(kept) => (kept.vault, kept.vault_bump),
            None => pda::ata_with_bump(&from.key, &from.base_token_program, &from.mint)
                .ok_or(Refusal::Degenerate("the curve has no token account"))?,
        };
        let mut curve = Curve {
            key: from.key,
            base: Side {
                mint: from.mint,
                token_program: from.base_token_program,
                native: false,
            },
            quote: Side {
                mint: quote_mint,
                token_program: from.quote_token_program,
                native: quote_mint == WRAPPED_SOL_MINT,
            },
            creator: from.creator,
            cashback: from.cashback,
            mayhem: from.mayhem,
            creator_rate: from.creator_rate,
            creation: from.creation,
            reserves: from.reserves,
            rent: from.rent,
            vault,
            curve_bump: from.curve_bump,
            vault_bump,
            own: Own {
                quote: None,
                v2: None,
            },
            mints: from.mints,
            vault_balance: from.vault_balance,
            vault_change: 0,
            worked: Worked::NONE,
        };
        curve.own = Own::of(&curve, kept);
        Ok(curve)
    }

    /// A curve from its account, at the address of `curve_bump`, and the
    /// accounts of its two mints: the quote's is `None` on a curve quoted
    /// in SOL.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        key: Address,
        curve_bump: u8,
        mint: Address,
        base_mint: &Account,
        quote_mint: Option<&Account>,
        state: &BondingCurve,
        lamports: u64,
        data_len: usize,
        kept: Option<&Curve>,
    ) -> Result<Curve, Refusal> {
        let base = Side {
            mint,
            token_program: base_mint.owner,
            native: false,
        };
        let quote_token_program = quote_mint.map_or(dad_token::address::TOKEN_PROGRAM, |m| m.owner);
        let quote = Side {
            mint: state.quote(),
            token_program: quote_token_program,
            native: quote_mint.is_none(),
        };
        let mints = MintUnits::of(&base, base_mint, &quote, quote_mint)?;
        // A field the account's bytes do not reach is one the curve
        // predates, and its absence has one meaning: a curve from before
        // creators has none, one from before cashback and mayhem is
        // neither, one from before a rate of its own is charged the fee
        // program's, and one from before fees were kept on the curve holds
        // none.
        let opening = Opening {
            key,
            mint,
            base_token_program: base.token_program,
            quote_mint: state.quote(),
            quote_token_program,
            creator: state.creator.unwrap_or_default(),
            cashback: state.is_cashback_coin.unwrap_or(false),
            mayhem: state.is_mayhem_mode.unwrap_or(false),
            creator_rate: CreatorRate::Known(state.creator_fee_bps.unwrap_or(0)),
            creation: Creation::Known {
                slot: state.created_at_slot,
                exempt: state.tax_exempt_creator,
            },
            reserves: Reserves {
                virtual_token: state.virtual_token_reserves,
                virtual_quote: state.virtual_quote_reserves,
                real_token: state.real_token_reserves,
                real_quote: state.real_quote_reserves,
                complete: state.complete,
            },
            rent: RentOf::Opened {
                lamports,
                data_len,
                held_fees: state
                    .creator_fee
                    .unwrap_or(0)
                    .saturating_add(state.protocol_fees.unwrap_or(0)),
            },
            vault_balance: VaultBalance::Read,
            curve_bump,
            mints: Some(mints),
        };
        Curve::open_kept(opening, kept)
    }

    /// **The same curve at another state of its frames**, with the creator
    /// rate the caller has for it now. Nothing is derived again: this is
    /// what a reader does at every frame of a curve it has opened.
    pub fn at(&self, state: &crate::frame::State, creator_rate: CreatorRate) -> Curve {
        Curve {
            creator_rate,
            reserves: state.reserves(),
            vault_balance: VaultBalance::Stated(state.base_vault.map(|vault| vault.0)),
            worked: Worked::NONE,
            ..self.clone()
        }
    }

    /// The curve's token account of its mint.
    pub fn vault(&self) -> Address {
        self.vault
    }

    /// The bump of the curve's own address, where it is `curve`, the curve
    /// of `mint`: what a derivation of it from the mint gives, kept.
    pub(crate) fn bump_of(&self, curve: &Address, mint: &Address) -> Option<u8> {
        (self.key == *curve && self.base.mint == *mint).then_some(self.curve_bump)
    }

    /// The curve's reserves, as what it was opened from had them.
    pub fn reserves(&self) -> &Reserves {
        &self.reserves
    }

    /// The coin trades with the V3 instructions: every coin but one that
    /// pays cashback, which they refuse.
    pub fn trades_v3(&self) -> bool {
        !self.cashback
    }

    /// **What a trade takes from the trader to keep the curve rent-exempt**,
    /// as a leg declares it where the trader pays for itself.
    /// The program brings the curve's account to its current length and
    /// wants its lamports to cover the rent of that length plus what on the
    /// curve is not the curve's: on a curve quoted in SOL its real reserves
    /// and the fees it holds for sweeping; on a curve quoted in a token,
    /// nothing. What is missing, the trader pays, buying or selling, and
    /// never more than that rent: an account that holds less than the
    /// curve owes has none of its rent, and the program takes the rent
    /// whole and no more, leaving the account as far behind what the
    /// curve owes as it was.
    ///
    /// The curve a swap leaves ([`Pool::quote_after`]) is missing what
    /// its account lacked less what that trade took: nothing where the
    /// account held what the curve owed, and what it was behind by where
    /// it did not, of which the next trade takes the rent at most again.
    ///
    /// A curve opened without its account does not know its lamports. It
    /// is budgeted the whole rent of the account at its full length: the
    /// most the program takes for an account of that length or shorter,
    /// whatever it holds and whatever rate its rent was paid at.
    ///
    /// `None` where the rate is not known ([`rent::lamports_per_byte_or_ceiling`]).
    pub fn rent_deficit(&self, accounts: &dyn Accounts) -> Option<u64> {
        self.rent_taken(accounts).ok()
    }

    /// [`Curve::rent_deficit`], or why the `Rent` sysvar the caller holds
    /// gives no rate to count it at.
    fn rent_taken(&self, accounts: &dyn Accounts) -> Result<u64, NoRate> {
        let (lamports, data_len, owed, swaps) = match self.rent {
            RentOf::Opened {
                lamports,
                data_len,
                held_fees,
            } => (
                lamports,
                data_len,
                self.owed(self.reserves.real_quote, held_fees),
                0,
            ),
            RentOf::Behind {
                short,
                data_len,
                swaps,
            } => (0, data_len, short, swaps),
            RentOf::Settled => return Ok(0),
            RentOf::Unknown => {
                let rate = rent::rate_or_ceiling(accounts)?;
                return Ok(rent::exempt(BondingCurve::LEN, rate));
            }
        };
        let rate = rent::rate_or_ceiling(accounts)?;
        Ok(still_lacking(lamports, data_len, owed, swaps, rate).min(rent_after(data_len, rate)))
    }

    /// What on the curve's account is not the curve's to count as rent: on
    /// a curve quoted in SOL its real reserves and the fees it holds for
    /// sweeping; on a curve quoted in a token, nothing.
    fn owed(&self, real_quote: u64, held_fees: u64) -> u64 {
        if self.quote.native {
            real_quote.saturating_add(held_fees)
        } else {
            0
        }
    }

    /// [`Curve::owed`], on the account's own numbers: its real reserves
    /// and the fees it holds, at the account's moment.
    fn owed_on(&self, account: &BondingCurve) -> u64 {
        let held_fees = account
            .creator_fee
            .unwrap_or(0)
            .saturating_add(account.protocol_fees.unwrap_or(0));
        self.owed(account.real_quote_reserves, held_fees)
    }

    /// **What the swap this curve is asked for leaves of its account's
    /// rent** ([`RentOf`]). A curve opened from its account knows what the
    /// account held. One opened without it asks the caller, which holds
    /// the account from before the swap or does not hold it: not held, or
    /// not a curve's, the account is taken to hold what the curve owes,
    /// as every account the program has made does, and the swap to settle
    /// it.
    fn rent_after_a_swap(&self, accounts: &dyn Accounts) -> RentOf {
        match self.rent {
            RentOf::Opened {
                lamports,
                data_len,
                held_fees,
            } => RentOf::after_a_swap(
                lamports,
                data_len,
                self.owed(self.reserves.real_quote, held_fees),
            ),
            RentOf::Behind {
                short,
                data_len,
                swaps,
            } => RentOf::Behind {
                short,
                data_len,
                swaps: swaps.saturating_add(1),
            },
            RentOf::Settled => RentOf::Settled,
            RentOf::Unknown => accounts
                .owned(&self.key, &PROGRAM)
                .ok()
                .and_then(|account| {
                    let state = BondingCurve::decode(&account.data)?;
                    Some(RentOf::after_a_swap(
                        account.lamports,
                        account.data.len(),
                        self.owed_on(&state),
                    ))
                })
                .unwrap_or(RentOf::Settled),
        }
    }

    /// **What the curve's account lacks of its rent, to the lamport**: the
    /// number a wallet that is not the trader's sends the curve ahead of
    /// the trade ([`trade::pay_the_curves_rent`]). It is sent, not
    /// allowed for, so it is never a ceiling: where the caller does not
    /// hold what decides it the answer is the address it needs. That is
    /// the `Rent` sysvar, and the curve's own account where the curve was
    /// opened without it.
    ///
    /// The number is the caller's copy's: the account's lamports, length,
    /// reserves and fees as the caller holds them, at the rate of the
    /// `Rent` sysvar as the caller holds it, which is no rate where it
    /// says more than the highest the chain has charged
    /// ([`rent::rate`]). It is at most the rent of an
    /// account of today's length at that rate, whatever the length of the
    /// copy: the most an account of that length or shorter that holds
    /// what the curve owes can lack. A copy that says more is declined
    /// (the module's page).
    fn rent_lacking(&self, accounts: &dyn Accounts) -> Result<u64, Decline> {
        let (lamports, data_len, owed, swaps) = match self.rent {
            RentOf::Settled => return Ok(0),
            RentOf::Opened {
                lamports,
                data_len,
                held_fees,
            } => (
                lamports,
                data_len,
                self.owed(self.reserves.real_quote, held_fees),
                0,
            ),
            RentOf::Behind {
                short,
                data_len,
                swaps,
            } => (0, data_len, short, swaps),
            // The account says what it holds and what it owes, at one
            // moment of its own.
            RentOf::Unknown => {
                let account = accounts.owned(&self.key, &PROGRAM)?;
                let state = BondingCurve::decode(&account.data)
                    .ok_or(Decline::Layout("the curve's account does not read"))?;
                (
                    account.lamports,
                    account.data.len(),
                    self.owed_on(&state),
                    0,
                )
            }
        };
        let rate = match accounts.get(&RENT_SYSVAR) {
            Held::Present(sysvar) => rent::rate(&sysvar.data).map_err(no_rate)?,
            Held::NotHeld => return Err(Decline::NotHeld(RENT_SYSVAR)),
            Held::Absent => return Err(Decline::Absent(RENT_SYSVAR)),
        };
        let lacking = still_lacking(lamports, data_len, owed, swaps, rate);
        // An account that holds what the curve owes lacks at most the rent
        // of an account of today's length: a copy that says it lacks more
        // is behind its own data, and is not sent after. The bound is that
        // one length's, not the copy's own.
        if lacking > rent::exempt(BondingCurve::LEN, rate) {
            return Err(Decline::Layout(
                "the caller's copy of the curve's account lacks more than the rent of a whole account",
            ));
        }
        Ok(lacking)
    }

    /// What the curve's token account holds: its balance where the curve
    /// was opened ([`VaultBalance`]), moved by the swaps applied to this
    /// curve. A frame that does not state it leaves it not held.
    fn vault_balance(&self, read: Reading<'_, Read>) -> Result<u64, Refusal> {
        let held = match self.vault_balance {
            VaultBalance::Read => match read.worked {
                Some(worked) => worked.vault.clone()?,
                None => token_account::balance(read.accounts, &self.vault)?,
            },
            VaultBalance::Stated(Some(held)) => held,
            VaultBalance::Stated(None) => return Err(Refusal::NotHeld(self.vault)),
        };
        u64::try_from(i128::from(held).saturating_add(self.vault_change)).map_err(|_| {
            Refusal::Degenerate("the curve's token account after the swaps does not fit a u64")
        })
    }

    /// `true` where a buy can go on past the curve's last token, which is
    /// what the token account is read for.
    fn goes_on_past_the_curve(&self) -> bool {
        !self.mayhem && self.trades_v3()
    }

    /// The fees a trade on this curve is charged: the fee program's row
    /// for the curve's quote, with the curve's own creator rate where it
    /// has one, and no creator share on a curve without a creator.
    fn fees(&self, accounts: &dyn Accounts) -> Result<Fees, Refusal> {
        let config = accounts.owned(&FEE_CONFIG, &FEE_PROGRAM)?;
        let row = FeeConfig::decode(&config.data)
            .ok_or(Refusal::Degenerate("the fee config does not read"))?
            .row(FeeClass::of(&self.quote.mint))
            .map_err(|e| Refusal::Unsupported(e.reason()))?;
        if row.lp != 0 {
            // No liquidity provider on a curve: who would be paid is not
            // known.
            return Err(Refusal::Unsupported(
                "a liquidity-provider share in the curve fee config",
            ));
        }
        let own = match self.creator_rate {
            CreatorRate::Known(bps) => bps,
            // Charged from this row: its creator rate, where it is not the
            // row's, is the curve's own. A trade in the coin's creation
            // slot is charged the row's protocol rate and the tax
            // together, and is charged from this row too.
            CreatorRate::Charged {
                protocol_bps,
                creator_bps,
            } if protocol_bps == row.protocol
                || self.taxed_rate(accounts, row.protocol) == Some(protocol_bps) =>
            {
                if creator_bps != row.creator {
                    creator_bps
                } else {
                    0
                }
            }
            // Charged from another row: the trade says nothing of this
            // curve, and its account would.
            CreatorRate::Charged { .. } => return Err(Refusal::NotHeld(self.key)),
        };
        let creator = if self.creator == Address::default() && !self.cashback {
            0
        } else if own != 0 {
            own
        } else {
            row.creator
        };
        Ok(Fees { creator, ..row })
    }

    /// **The protocol rate of a trade in the coin's creation slot**: the
    /// row's `protocol` and the tax the caller's `Global` states, where
    /// that tax is above zero. `None` where there is none, or the
    /// `Global` does not read.
    fn taxed_rate(&self, accounts: &dyn Accounts, protocol: u64) -> Option<u64> {
        Curve::block0_tax(accounts)
            .ok()
            .filter(|tax| *tax > 0)
            .map(|tax| protocol.saturating_add(tax))
    }

    /// The creation-slot tax the program's `Global` states, in basis
    /// points.
    fn block0_tax(accounts: &dyn Accounts) -> Result<u64, Refusal> {
        let global = accounts.owned(&GLOBAL, &PROGRAM)?;
        Global::block0_tax_of(&global.data)
            .ok_or(Refusal::Degenerate("the Global account does not read"))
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

    /// The mint a curve is quoted in must be one a trade can move whole.
    /// The program creates the curve's own mint itself, plain; a quote is
    /// any mint the program lists, and a Token-2022 one can withhold a fee
    /// on every transfer, be paused by its issuer, call a program, or not
    /// transfer at all.
    fn quote_moves(&self, accounts: &dyn Accounts) -> Result<(), Refusal> {
        let (mint, token_program) = (&self.quote.mint, &self.quote.token_program);
        if token_mint::transfer_fee(accounts, mint, token_program)?.is_some() {
            return Err(Refusal::Unsupported(
                "a transfer fee on the mint a curve is quoted in",
            ));
        }
        let guards = token_mint::guards(accounts, mint, token_program)?;
        if guards.paused {
            return Err(Refusal::Inactive(
                "the mint the curve is quoted in is paused",
            ));
        }
        if guards.blocks_transfer() {
            return Err(Refusal::Unsupported(
                "the mint a curve is quoted in calls a program on transfer, or does not transfer",
            ));
        }
        Ok(())
    }

    /// **The fees of a trade at `clock`'s slot by `trader`**, where it is
    /// known, the quote's mint moving whole, as they were worked out or
    /// as they read: with the creation-slot tax on the protocol's rate
    /// where the trade may pay it ([`Creation`]), and only there is the
    /// `Global` read for it.
    fn charged(
        &self,
        read: Reading<'_, Read>,
        clock: &Clock,
        trader: Option<&Address>,
    ) -> Result<Fees, Refusal> {
        let fees = match read.worked {
            Some(worked) => {
                worked.moves.clone()?;
                worked.fees.clone()?
            }
            None => {
                self.quote_moves(read.accounts)?;
                self.fees(read.accounts)?
            }
        };
        let creation = match read.worked {
            Some(worked) => worked.creation,
            None => self.creation.of(&self.key, read.accounts),
        };
        if !creation.may_tax(clock, trader) {
            return Ok(fees);
        }
        let tax = match read.worked {
            Some(worked) => worked.tax.clone()?,
            None => Curve::block0_tax(read.accounts)?,
        };
        Ok(Fees {
            protocol: fees.protocol.saturating_add(tax),
            ..fees
        })
    }

    /// What the migration of the curve keeps of the quote it deposits.
    fn migration_fee(accounts: &dyn Accounts) -> Result<u64, Refusal> {
        let global = accounts.owned(&GLOBAL, &PROGRAM)?;
        Global::decode(&global.data)
            .and_then(|global| global.pool_migration_fee)
            .ok_or(Refusal::Degenerate("the Global account does not read"))
    }

    /// **A trade priced whole** ([`Priced`]): what it pays, the atom it may
    /// leave, and how it moves the curve, for whoever carries the curve from
    /// one trade to the next. `trader` as in [`Self::quote_for`]; `None` is
    /// a wallet nobody knows.
    pub fn priced(&self, q: &Query<'_>, trader: Option<&Address>) -> Result<Priced, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        // What the descriptor says, then what the curve's own account
        // says: both before any other account is read, so a curve that
        // does not trade never asks for one.
        let trade = self.trade_of(&q.input, q.amount, q.mode)?;
        if self.reserves.complete {
            return Err(Refusal::Inactive("the curve is complete"));
        }
        if self.reserves.virtual_token == 0 || self.reserves.virtual_quote == 0 {
            return Err(Refusal::Degenerate("the curve has no virtual reserves"));
        }
        let read = self.worked.read(q.accounts);
        let fees = self.charged(read, q.clock, trader)?;
        let after = Migration { curve: self, read };
        price::price(&self.reserves, fees, trade, &after)
    }

    /// **What a trade `trader` signs pays** ([`dad_venue::Pool::quote`]
    /// for a known wallet): in the coin's creation slot the curve's exempt
    /// creator is quoted without the tax, which a quote of no wallet
    /// carries ([`Creation`]). Any other wallet, and any trade from the
    /// next slot on, is quoted as [`dad_venue::Pool::quote`] quotes it.
    pub fn quote_for(&self, q: &Query<'_>, trader: &Address) -> Result<Quoted, Refusal> {
        self.priced(q, Some(trader))
            .map(|priced| self.quoted(&priced))
    }

    /// **The program's own units for a trade of `amounts` on this curve**
    /// ([`FIRST_FAMILY_SOL_BUY_EXACT_IN_COMPUTE_UNITS`] and the eleven
    /// after it), less what a mayhem coin quoted in a token burns less
    /// ([`MAYHEM_LESS_COMPUTE_UNITS`]).
    fn own_units(&self, amounts: Amounts) -> u32 {
        let (exact_in, pinned, sale) = match (self.trades_v3(), self.quote.native) {
            (true, true) => (
                FIRST_FAMILY_SOL_BUY_EXACT_IN_COMPUTE_UNITS,
                FIRST_FAMILY_SOL_BUY_COMPUTE_UNITS,
                FIRST_FAMILY_SOL_SELL_COMPUTE_UNITS,
            ),
            (true, false) => (
                FIRST_FAMILY_TOKEN_BUY_EXACT_IN_COMPUTE_UNITS,
                FIRST_FAMILY_TOKEN_BUY_COMPUTE_UNITS,
                FIRST_FAMILY_TOKEN_SELL_COMPUTE_UNITS,
            ),
            (false, true) => (
                SECOND_FAMILY_SOL_BUY_EXACT_IN_COMPUTE_UNITS,
                SECOND_FAMILY_SOL_BUY_COMPUTE_UNITS,
                SECOND_FAMILY_SOL_SELL_COMPUTE_UNITS,
            ),
            (false, false) => (
                SECOND_FAMILY_TOKEN_BUY_EXACT_IN_COMPUTE_UNITS,
                SECOND_FAMILY_TOKEN_BUY_COMPUTE_UNITS,
                SECOND_FAMILY_TOKEN_SELL_COMPUTE_UNITS,
            ),
        };
        let own = match amounts {
            Amounts::BuyExactIn { .. } => exact_in,
            Amounts::BuyExactOut { .. } => pinned,
            Amounts::Sell { .. } => sale,
        };
        if self.mayhem && !self.quote.native {
            own.saturating_sub(MAYHEM_LESS_COMPUTE_UNITS)
        } else {
            own
        }
    }

    /// **The transfers of the quote a trade of this curve makes**, at the
    /// most ([`FIRST_FAMILY_QUOTE_TRANSFERS`]): none on a curve quoted in
    /// SOL, and one less for a mayhem coin.
    fn quote_transfers(&self) -> u32 {
        if self.quote.native {
            return 0;
        }
        let transfers = if self.trades_v3() {
            FIRST_FAMILY_QUOTE_TRANSFERS
        } else {
            SECOND_FAMILY_QUOTE_TRANSFERS
        };
        transfers.saturating_sub(u32::from(self.mayhem))
    }

    /// **What the end of the curve makes a buy of `amounts` burn**
    /// ([`COMPLETION_COMPUTE_UNITS`]): nothing where the buy cannot take
    /// the curve's last token. A pinned buy takes it where it asks for
    /// every real token or more; a buy of a pinned spend can only where
    /// the spend, before any fee, is what the curve's price asks for all
    /// of them, or more.
    fn end_units(&self, amounts: Amounts) -> u32 {
        let r = &self.reserves;
        let reaches = match amounts {
            Amounts::BuyExactOut { tokens, .. } => tokens >= r.real_token,
            Amounts::BuyExactIn { quote, .. } => {
                // `quote` buys every real token where quote × (virtual −
                // real) ≥ virtual quote × real.
                match r.virtual_token.checked_sub(r.real_token) {
                    Some(left) if left > 0 => {
                        u128::from(quote) * u128::from(left)
                            >= u128::from(r.virtual_quote) * u128::from(r.real_token)
                    }
                    _ => true,
                }
            }
            Amounts::Sell { .. } => false,
        };
        if !reaches {
            0
        } else if self.goes_on_past_the_curve() {
            PAST_THE_CURVE_COMPUTE_UNITS
        } else {
            COMPLETION_COMPUTE_UNITS
        }
    }

    /// **What the two mints make a trade burn, read now** from what the
    /// caller holds: for a curve opened from its frames, which carry no
    /// mint. A transfer under SPL Token is one number whatever the mint's
    /// bytes, and the program looks through no such mint: only a mint
    /// under Token-2022 is read. The coin, which the program made with its
    /// metadata in its mint and nobody to update it, is declared at the
    /// costliest such a coin can be where the caller does not hold it
    /// ([`ceiling::METADATA_COIN`]); a quote under Token-2022 that is not
    /// held is named.
    fn mints_now(&self, accounts: &dyn Accounts) -> Result<MintUnits, Decline> {
        let read =
            |side: &Side, stand_in: Option<&'static [u8]>| -> Result<Option<MintBytes>, Decline> {
                if side.native || side.token_program != TOKEN_2022_PROGRAM {
                    Ok(None)
                } else {
                    Ok(Some(ceiling::held_or(
                        accounts,
                        &side.mint,
                        &side.token_program,
                        stand_in,
                    )?))
                }
            };
        // A transfer, the look, and what a wallet's account adds to one
        // to it and from it: under SPL Token nothing to it and the
        // delegate's from it, whatever the mint.
        let units =
            |side: &Side, mint: &Option<MintBytes>| -> Result<(u32, u32, u32, u32), Decline> {
                Ok(match mint {
                    Some(mint) => (
                        transfer_of(side, mint)?,
                        look_through(side, mint)?,
                        wallets_of(side, mint, false)?,
                        wallets_of(side, mint, true)?,
                    ),
                    None if side.native => (0, 0, 0, 0),
                    None => (
                        compute::TOKEN_TRANSFER_UNITS,
                        0,
                        0,
                        compute::TOKEN_OWN_FROM_UNITS,
                    ),
                })
            };
        let coin = read(&self.base, Some(&ceiling::METADATA_COIN))?;
        let (base_transfer, _, base_to_a_wallet, base_from_a_wallet) = units(&self.base, &coin)?;
        let (quote_transfer, quote_look, quote_to_a_wallet, quote_from_a_wallet) =
            units(&self.quote, &read(&self.quote, None)?)?;
        Ok(MintUnits {
            base_transfer,
            quote_transfer,
            quote_look,
            base_to_a_wallet,
            base_from_a_wallet,
            quote_to_a_wallet,
            quote_from_a_wallet,
        })
    }

    fn quoted(&self, priced: &Priced) -> Quoted {
        Quoted {
            amount: priced.amount,
            fee_amount: priced.fee,
            fee_mint: self.quote.mint,
            walk_steps: None,
        }
    }
}

/// A leg that needs the rate of a `Rent` sysvar that gives none is
/// declined for the reason the sysvar gives none: bytes that do not read,
/// a threshold that is not read, or a rate above the highest the chain
/// has charged, which is a wrong copy or a constant to raise
/// ([`NoRate`]).
fn no_rate(why: NoRate) -> Decline {
    Decline::Config(why.reason())
}

/// The rent of a curve's account of `data_len` bytes at the length a trade
/// leaves it at: the curve's full length, or its own where it is longer.
fn rent_after(data_len: usize, rate: u64) -> u64 {
    rent::exempt(data_len.max(BondingCurve::LEN), rate)
}

/// What an account of `data_len` bytes holding `lamports` lacks to be
/// rent-exempt at `rate` at the length a trade leaves it at, with `owed`
/// lamports on it that are not its rent. More than that rent where the
/// account holds less than `owed`.
fn lacking(lamports: u64, data_len: usize, owed: u64, rate: u64) -> u64 {
    rent_after(data_len, rate)
        .saturating_add(owed)
        .saturating_sub(lamports)
}

/// [`lacking`], after `swaps` trades on the account since: each took what
/// the account lacked then, and at most the rent of the length a trade
/// leaves it at.
fn still_lacking(lamports: u64, data_len: usize, owed: u64, swaps: u32, rate: u64) -> u64 {
    lacking(lamports, data_len, owed, rate)
        .saturating_sub(rent_after(data_len, rate).saturating_mul(u64::from(swaps)))
}

/// The pool a curve's migration opens, read from what the caller holds.
struct Migration<'a> {
    curve: &'a Curve,
    read: Reading<'a, Read>,
}

impl AfterCurve for Migration<'_> {
    /// The tokens the migration deposits are what the curve's token
    /// account holds beyond the real reserves; the quote is the curve's
    /// real quote after its last sale, less the migration's fee on a curve
    /// quoted in SOL. A coin that trades V2, and a mayhem one, have no
    /// second part: past the curve's last token their buy fails on chain.
    fn pool(&self, cost: u64) -> Result<(u64, u64), Refusal> {
        let curve = self.curve;
        if !curve.goes_on_past_the_curve() {
            return Err(Refusal::NoDepth);
        }
        let tokens = curve
            .vault_balance(self.read)?
            .checked_sub(curve.reserves.real_token)
            .filter(|tokens| *tokens > 0)
            .ok_or(Refusal::Degenerate(
                "the curve's token account holds no more than its real tokens",
            ))?;
        let fee = if curve.quote.native {
            match self.read.worked {
                Some(worked) => worked.migration_fee.clone()?,
                None => Curve::migration_fee(self.read.accounts)?,
            }
        } else {
            0
        };
        let quote = curve
            .reserves
            .real_quote
            .checked_add(cost)
            .and_then(|quote| quote.checked_sub(fee))
            .filter(|quote| *quote > 0)
            .ok_or(Refusal::Degenerate(
                "the migration would deposit no quote into the pool",
            ))?;
        Ok((tokens, quote))
    }
}

impl Pool for Curve {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// Kernel 2 on the curve's virtual reserves (offsets 8 and 16 of its
    /// account), for a sale: the product less each share of the fee, at
    /// most the real quote (offset 32). The fee charged at `clock`, the
    /// creation slot's tax included there. A buy is no candidate: the
    /// curve takes its spend only whole (net and fee shares the spend to
    /// the atom, `CURVE_BUY_WHOLE`), and a share the program gives a
    /// group's candidate is rarely whole, so it would be priced at nothing
    /// and the group refused. A complete curve is no candidate; one that
    /// completes before the landing has nothing real, and is priced at
    /// nothing.
    fn jit(&self, input: &Address, accounts: &dyn Accounts, clock: &Clock) -> Option<JitReads> {
        match self.trade_of(input, 1, Mode::ExactIn).ok()? {
            Trade::Sell(_) => {}
            Trade::BuyExactIn(_) | Trade::BuyExactOut(_) => return None,
        }
        if self.reserves.complete {
            return None;
        }
        let read = self.worked.read(accounts);
        let fees = self.charged(read, clock, None).ok()?;
        let rate = |b: u64| u16::try_from(b).ok();
        let rates = [rate(fees.lp)?, rate(fees.protocol)?, rate(fees.creator)?];
        let at = |off: u16| JitRead {
            account: self.key,
            neg: false,
            off,
            signed: false,
        };
        let (mode, input, output, cap) = (dad_venue::CURVE_SELL, at(8), at(16), at(32));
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
                input: vec![input],
                in_cap: Vec::new(),
                output: vec![output],
                out_cap: vec![cap],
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

    /// The curve at the state its account has now, with the addresses
    /// derived for it that the account still answers for: its own, its
    /// token accounts', the ones of its own a trade names. Opening it
    /// again derives none of them while its mint, its token programs, its
    /// quote and its creator are the same.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        let at = Candidate::of_mint(self.key, self.base.mint);
        Some(crate::open(&at, accounts, Some(self)).map(|curve| Arc::new(curve) as Arc<dyn Pool>))
    }

    /// The fee program's config; the program's `Global`; the curve's token
    /// account, where a buy can go on past the curve and the balance is
    /// the caller's to hold; the `Rent` sysvar; and the quote's mint where
    /// it lives under Token-2022. A leg also reads the trader's volume
    /// accumulator, which is the request's and not the curve's: not held,
    /// it is created first, never refused. A leg of a curve opened from its
    /// frames reads its mints under Token-2022, for what a transfer of
    /// each burns, and names one it does not hold. And a leg another wallet pays
    /// for, on a curve opened without its account, reads that account:
    /// what the curve lacks of its rent is sent, not budgeted, and is
    /// named where it is not held.
    /// The trader's volume accumulator.
    fn trader_reads(&self, trader: &Address) -> Vec<Address> {
        program::user_volume_accumulator(trader)
            .into_iter()
            .collect()
    }

    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = vec![FEE_CONFIG, GLOBAL];
        if self.goes_on_past_the_curve() && self.vault_balance == VaultBalance::Read {
            keys.push(self.vault);
        }
        keys.push(RENT_SYSVAR);
        if self.quote.token_program == TOKEN_2022_PROGRAM {
            keys.push(self.quote.mint);
        }
        keys
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.priced(q, None).map(|priced| self.quoted(&priced))
    }

    /// The atom a buy's net and fees may round away from its spend
    /// ([`price::Priced::left`]); of a buy with no answer, dust too.
    fn keeps_input(&self, q: &Query<'_>) -> Kept {
        if q.input != self.quote.mint {
            return Kept::Nothing;
        }
        match self.priced(q, None) {
            Ok(priced) if priced.left == 0 => Kept::Nothing,
            _ => Kept::Dust,
        }
    }

    /// Whether the quote's mint moves whole, the fees, the creation-slot
    /// tax where a trade of the curve may pay it, and what a buy that goes
    /// on past the curve reads: the curve's token account, and what the
    /// migration keeps.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| {
            let past = self.goes_on_past_the_curve();
            let creation = self.creation.of(&self.key, accounts);
            // What no buy of this curve reads is not read here.
            Read {
                moves: self.quote_moves(accounts),
                fees: self.fees(accounts),
                tax: if creation.ever() {
                    Curve::block0_tax(accounts)
                } else {
                    Ok(0)
                },
                creation,
                vault: match self.vault_balance {
                    VaultBalance::Read if past => token_account::balance(accounts, &self.vault),
                    VaultBalance::Read | VaultBalance::Stated(_) => Err(Refusal::NoDepth),
                },
                migration_fee: if past && self.quote.native {
                    Self::migration_fee(accounts)
                } else {
                    Err(Refusal::NoDepth)
                },
            }
        });
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.spot(q)
    }

    /// The quote, and the curve as the swap leaves it: its reserves moved,
    /// complete when no real token is left, its token account less the
    /// tokens that left it (or plus those a sale brought), and of its rent
    /// what the swap could not settle: nothing, where its account held
    /// what the curve owed (the module's page).
    fn quote_after(&self, q: &Query<'_>) -> Option<After> {
        Some(self.priced(q, None).and_then(|priced| {
            let moved = priced.moved;
            let overflow = Refusal::Degenerate("the curve after the swap does not fit a u64");
            let reserves = self.reserves.after(&moved).ok_or(overflow.clone())?;
            let tokens = i128::from(moved.vault);
            let vault_change = if moved.buy {
                self.vault_change.checked_sub(tokens)
            } else {
                self.vault_change.checked_add(tokens)
            }
            .ok_or(overflow.clone())?;
            // A balance the curve was opened with must still be one after
            // the swap: a state that holds fewer tokens than the swap takes
            // is not the curve's.
            if let VaultBalance::Stated(Some(held)) = self.vault_balance {
                u64::try_from(i128::from(held).saturating_add(vault_change))
                    .map_err(|_| overflow)?;
            }
            let after: Arc<dyn Pool> = Arc::new(Curve {
                reserves,
                rent: self.rent_after_a_swap(q.accounts),
                vault_change,
                ..self.clone()
            });
            Ok((self.quoted(&priced), after))
        }))
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let buy = if req.input == self.quote.mint && req.output == self.base.mint {
            true
        } else if req.input == self.base.mint && req.output == self.quote.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the curve's"));
        };
        // What the program cannot do, from the descriptor, before anything
        // is read.
        let pair = self.pair();
        if req.pays_another_wallet() && !INFO.pays_another_wallet(&pair, &req.input) {
            return Err(Decline::Recipient("a sale pays only the wallet that signs"));
        }
        if req.mode == Mode::ExactOut && !INFO.pins(&pair, &req.input) {
            return Err(Decline::ExactOutShape(
                "no instruction pins the output of a sale",
            ));
        }
        // What the curve's own account rules out. A coin that pays cashback
        // trades V2, which names its creator's vault.
        if !self.trades_v3() && self.creator == Address::default() {
            return Err(Decline::Layout("a coin that pays cashback has no creator"));
        }

        let no_address = Decline::Layout("an address of the trade cannot be derived");
        let ata = |owner: &Address, side: &Side| {
            pda::ata(owner, &side.token_program, &side.mint).ok_or(no_address.clone())
        };
        // An address the program derives too, and its tries beyond the
        // first.
        let derived = |owner: &Address, side: &Side| {
            pda::ata_with_bump(owner, &side.token_program, &side.mint)
                .map(|(address, bump)| (address, beyond(bump)))
                .ok_or(no_address.clone())
        };
        // What the two mints make the trade burn: read off them when the
        // curve was opened, or now, for a curve opened from its frames.
        let mints = match self.mints {
            Some(mints) => mints,
            None => self.mints_now(accounts)?,
        };
        let global = accounts.owned(&GLOBAL, &PROGRAM)?;
        let global = Global::decode(&global.data)
            .ok_or(Decline::Config("the Global account does not read"))?;
        let buyback_wallet = global.buyback_recipient(&req.payer).ok_or(Decline::Config(
            "the Global account lists no buyback recipient",
        ))?;
        let (accumulator, accumulator_beyond) =
            program::user_volume_accumulator_with_bump(&req.trader)
                .map(|(address, bump)| (address, beyond(bump)))
                .ok_or(no_address.clone())?;
        // The account is the trader's accumulator only where the program
        // owns it: an address somebody sent lamports to is not one yet.
        let accumulator_is = match accounts.get(&accumulator) {
            Held::Present(account) if account.owner == PROGRAM => Accumulator::Exists,
            Held::Present(account) => Accumulator::Create {
                funded: account.lamports,
            },
            Held::Absent => Accumulator::Create { funded: 0 },
            Held::NotHeld => Accumulator::Unknown,
        };

        let amounts = match (buy, req.mode) {
            // The program refuses a buy whose minimum is zero
            // (`BuyZeroAmount`): an exact-in buy asks at least one atom.
            (true, Mode::ExactIn) => Amounts::BuyExactIn {
                quote: req.amount_in,
                min_tokens: req.min_out().max(1),
            },
            (true, Mode::ExactOut) => Amounts::BuyExactOut {
                tokens: req.amount_out,
                max_quote: req.max_in(),
            },
            // The program takes a sale with any minimum, zero too, and
            // holds what the curve pays to it: the minimum of a sale is
            // the request's. Where the trade creates the trader's
            // accumulator it does so before that check, out of the
            // wallet's lamports as they are before the sale pays; the
            // rent is the leg's to declare (`payer_rent`), not the
            // minimum's to carry.
            (false, _) => Amounts::Sell {
                tokens: req.amount_in,
                min_quote: req.min_out(),
            },
        };

        // The trader gives, the recipient receives. A side in SOL is the
        // trader's own lamports.
        let (trader_side, recipient_side) = if buy {
            (&self.quote, &self.base)
        } else {
            (&self.base, &self.quote)
        };
        let source_account = ata(&req.trader, trader_side)?;
        let destination_account = ata(&req.recipient, recipient_side)?;
        let (user_base, user_quote) = if buy {
            (destination_account, source_account)
        } else {
            (source_account, destination_account)
        };
        let own = |address: Option<(Address, u8)>| {
            address
                .map(|(address, bump)| (address, beyond(bump)))
                .ok_or(no_address.clone())
        };
        let (curve_quote, curve_quote_beyond) = own(self.own.quote)?;
        let (buyback_quote, buyback_quote_beyond) = derived(&buyback_wallet, &self.quote)?;
        // The addresses the program derives for the trade, each counted by
        // its tries beyond the first: on a curve quoted in a token it
        // derives the token accounts of the quote it moves tokens through
        // twice.
        let twice = if self.quote.native { 1 } else { 2 };
        let mut tries_beyond = accumulator_beyond
            + beyond(self.curve_bump)
            + beyond(self.vault_bump)
            + twice * curve_quote_beyond;
        let named = trade::Accounts {
            mint: self.base.mint,
            quote_mint: self.quote.mint,
            base_token_program: self.base.token_program,
            quote_token_program: self.quote.token_program,
            curve: self.key,
            curve_base: self.vault,
            curve_quote,
            trader: req.trader,
            user_base,
            user_quote,
            user_volume_accumulator: accumulator,
            buyback: if self.quote.native {
                buyback_wallet
            } else {
                buyback_quote
            },
        };

        // The token accounts the trade needs to exist: the one of the mint
        // it moves, and on a curve quoted in a token every account of the
        // quote the instruction names, in the instruction's order.
        let needs = |address: Address, owner: Address, side: &Side| {
            trade::token_account(address, owner, side.mint, side.token_program)
        };
        let user_base_owner = if buy { req.recipient } else { req.trader };
        let user_quote_owner = if buy { req.trader } else { req.recipient };
        let mut token_accounts: Vec<TokenAccount> =
            vec![needs(user_base, user_base_owner, &self.base)];
        let swap = if self.trades_v3() {
            if !self.quote.native {
                token_accounts.push(needs(user_quote, user_quote_owner, &self.quote));
                token_accounts.push(needs(buyback_quote, buyback_wallet, &self.quote));
                tries_beyond += buyback_quote_beyond;
            }
            trade::v3(&named, amounts)
        } else {
            let fee_recipient = if self.mayhem {
                global.reserved_fee_recipient
            } else {
                global.fee_recipient
            }
            .ok_or(Decline::Config("the Global account names no fee recipient"))?;
            // Derived when the curve was opened: a coin that pays
            // cashback has them.
            let v2 = self.own.v2.ok_or(no_address.clone())?;
            let (creator_vault, creator_vault_beyond) = own(v2.creator_vault)?;
            let (sharing_config, sharing_config_beyond) = own(v2.sharing_config)?;
            let (fee_recipient_quote, fee_recipient_quote_beyond) =
                derived(&fee_recipient, &self.quote)?;
            let (creator_vault_quote, creator_vault_quote_beyond) = own(v2.creator_vault_quote)?;
            let (accumulator_quote, accumulator_quote_beyond) = derived(&accumulator, &self.quote)?;
            tries_beyond += creator_vault_beyond
                + sharing_config_beyond
                + twice
                    * (fee_recipient_quote_beyond
                        + buyback_quote_beyond
                        + creator_vault_quote_beyond
                        + accumulator_quote_beyond);
            let more = V2Accounts {
                fee_recipient,
                fee_recipient_quote,
                buyback_wallet,
                buyback_quote,
                creator_vault,
                creator_vault_quote,
                sharing_config,
                user_volume_accumulator_quote: accumulator_quote,
            };
            if !self.quote.native {
                token_accounts.extend([
                    needs(more.fee_recipient_quote, fee_recipient, &self.quote),
                    needs(buyback_quote, buyback_wallet, &self.quote),
                    needs(curve_quote, self.key, &self.quote),
                    needs(user_quote, user_quote_owner, &self.quote),
                    needs(more.creator_vault_quote, creator_vault, &self.quote),
                    needs(more.user_volume_accumulator_quote, accumulator, &self.quote),
                ]);
            }
            trade::v2(&named, &more, amounts)
        };

        // What the leg's instructions take as rent, at most: the
        // accumulator, and what the curve lacks. Both are the payer's.
        // The program takes them from the trader's lamports inside the
        // trade, which is the payer's own where the trader pays. Where
        // another wallet pays, the payer pays each ahead of the trade and
        // the trade finds nothing to take: the program's own creation of
        // the accumulator, which the payer funds, and a transfer to the
        // curve of what it lacks.
        let sponsored = req.payer != req.trader;
        // Budgeted at the chain's rate, or at the ceiling where the
        // caller does not hold the `Rent` sysvar.
        let budget_rate = rent::rate_or_ceiling(accounts).map_err(no_rate)?;
        let accumulator_rent = rent::exempt(ACCUMULATOR_LEN, budget_rate);
        // What the curve lacks of its rent. Where another wallet pays, it
        // is sent ahead of the trade, and what is sent is a number, never
        // a ceiling: a lamport too many would stay on the curve. Where the
        // trader pays, the trade takes it.
        let deficit = if sponsored {
            self.rent_lacking(accounts)?
        } else {
            self.rent_taken(accounts).map_err(no_rate)?
        };
        // What the curve's rent makes the trade itself burn, where the
        // trader pays: the program moves what the account lacks from the
        // trader, and extends an account of an earlier length first.
        let rent_units = if sponsored {
            0
        } else {
            let short = match self.rent {
                RentOf::Opened { data_len, .. } => data_len < BondingCurve::LEN,
                RentOf::Unknown => true,
                RentOf::Settled | RentOf::Behind { .. } => false,
            };
            (if deficit > 0 {
                CURVE_RENT_COMPUTE_UNITS
            } else {
                0
            }) + if short {
                CURVE_EXTENSION_COMPUTE_UNITS
            } else {
                0
            }
        };
        // What the creation-slot tax makes the trade burn while its rate is
        // above zero: in the coin's creation slot, by any trader, the most
        // a trade there burns; at any other slot, what reading it costs.
        let tax_units = if global.block0_tax_bps == 0 {
            0
        } else if self.creation.of(&self.key, accounts).may_tax(clock, None) {
            CREATION_SLOT_TAX_COMPUTE_UNITS
        } else {
            TAX_RATE_COMPUTE_UNITS
        };
        // The transfers from and to the wallets' accounts, the trader's
        // and the recipient's, each declared at what such an account
        // costs at its costliest besides: a buy moves the coin to the
        // recipient and every transfer of the quote from the trader, a
        // sale the coin from the trader and the quote once to the trader;
        // the last transfer from the trader's account clearing its
        // delegate, once, where the trade takes from a token account. And
        // what the program reads more of each of the wallets' accounts.
        let quote_transfers = self.quote_transfers();
        let wallets_units = if buy {
            let cleared = if self.quote.native {
                0
            } else {
                compute::cleared_units(&self.quote.token_program)
            };
            mints
                .base_to_a_wallet
                .saturating_add(quote_transfers.saturating_mul(mints.quote_from_a_wallet))
                .saturating_add(cleared)
        } else {
            mints
                .base_from_a_wallet
                .saturating_add(quote_transfers.min(1) * mints.quote_to_a_wallet)
                .saturating_add(compute::cleared_units(&self.base.token_program))
        };
        let wallets_read = 1 + u32::from(!self.quote.native);
        // The trade: the program's own units and its look through the
        // quote's mint, the coin moved once and the quote as many times as
        // the family moves it, each at what its token program burns for
        // the mint, what the wallets' accounts add to them, the tries of
        // the addresses the program derives, what the curve's rent makes
        // it do, and the end of the curve where the buy may reach it.
        let swap_units = self
            .own_units(amounts)
            .saturating_add(mints.quote_look)
            .saturating_add(mints.base_transfer)
            .saturating_add(quote_transfers.saturating_mul(mints.quote_transfer))
            .saturating_add(wallets_units)
            .saturating_add(compute::OWN_READ_UNITS * wallets_read)
            .saturating_add(COMPUTE_UNITS_A_TRY.saturating_mul(tries_beyond))
            .saturating_add(rent_units)
            .saturating_add(tax_units)
            .saturating_add(self.end_units(amounts));
        // The trade and the creation of the accumulator, which derives the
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
                .saturating_add(COMPUTE_UNITS_A_TRY.saturating_mul(accumulator_beyond))
        };
        let create = || trade::init_user_volume_accumulator(&req.payer, &req.trader, &accumulator);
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
        // is created there, and the curve's deficit where another wallet
        // pays. The rest the trade takes, in the swap.
        let mut rent_ahead = if before.is_empty() {
            0
        } else {
            accumulator_cost
        };
        if sponsored && deficit > 0 {
            before.insert(
                0,
                trade::pay_the_curves_rent(&req.payer, &self.key, deficit),
            );
            compute_units += RENT_TRANSFER_COMPUTE_UNITS;
            rent_ahead += deficit;
        }

        Ok(Leg {
            swap,
            // A pinned output goes verbatim: its first amount is the tokens
            // wanted.
            amount_in_at: match req.mode {
                Mode::ExactIn => Some(trade::FIRST_AMOUNT_AT),
                Mode::ExactOut => None,
            },
            amount_in_mask: None,
            source: if trader_side.native {
                req.trader
            } else {
                source_account
            },
            destination: if recipient_side.native {
                req.trader
            } else {
                destination_account
            },
            input_token_program: trader_side.token_program,
            output_token_program: recipient_side.token_program,
            before,
            token_accounts,
            payer_rent: deficit.saturating_add(accumulator_cost),
            rent_ahead,
            compute_units,
        })
    }
}
