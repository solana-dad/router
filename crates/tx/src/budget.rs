//! **The two budgets a transaction declares**: the compute units it may
//! burn, and the bytes of the accounts it loads.
//!
//! Both err on the side that lands. A compute limit under what the
//! transaction burns fails it with the fee paid; one over costs the
//! priority fee on the units not used, because the chain charges the limit
//! and not the burn, and a scheduler that ranks a transaction by its fee
//! for each unit of its limit ranks it lower. So the compute limit is
//! counted, not padded: what each leg is declared at, what each
//! instruction that creates a token account burns ([`Creation`]), and one
//! margin over the sum. A loaded-bytes limit under what the runtime loads
//! fails the transaction before it runs; one over costs a few units of
//! block space.

use dad_token::address::{
    ASSOCIATED_TOKEN_PROGRAM, COMPUTE_BUDGET_PROGRAM, INSTRUCTIONS_SYSVAR, SYSTEM_PROGRAM,
    TOKEN_2022_PROGRAM, TOKEN_PROGRAM,
};

use dad_venue::{Image, Info, Kind, Leg, LegReq};
use solana_address::Address;
use solana_instruction::Instruction;

/// The most compute units a transaction has.
pub const COMPUTE_UNITS_MOST: u32 = 1_400_000;

/// **What each address the associated token program tries burns.** The
/// program finds an account's address as the chain derives it, from bump
/// 255 down to the account's own, and the runtime charges it 1,500 units
/// for each one tried: one try for an address of bump 255, which is one
/// address in two, and nine or more for one in 256. It is the whole of
/// what the bump moves: measured at 1, 2, 5 and 9 tries on every mint of
/// the recorded cases, and at 12 on one mint of each token program, an
/// instruction burns the same but for 1,500 a try.
pub const COMPUTE_UNITS_A_TRY: u32 = 1_500;

/// **What a creation burns besides its tries where the account is
/// there**: the program reads the account, holds it to its owner and its
/// mint, and ends.
///
/// Measured on the associated token program: 2,838 where the payer is the
/// account's owner and 2,937 where it is another wallet; 19 more under
/// Token-2022, one more for a native account, 26 more for an account
/// with a delegate and 30 for one with a close authority. This is the
/// highest of them, a native account under Token-2022 with a delegate and
/// a close authority that another wallet pays for; the lowest is 175
/// under it. The two token programs differ by 19 units here: one number
/// for both.
///
/// Nothing else was found to move this kind, on any mint or account of
/// the cases, nor on Token-2022 mints written with up to eighteen
/// extensions and the longest metadata, the heaviest a chain can hold,
/// but what the rest of the transaction says of the instruction's
/// accounts, and that only lowers it. A program is handed
/// each account as the whole message marks it, and where another
/// instruction has the account's owner sign, or names the owner or the
/// mint as written to, the creation burns a unit less for each.
pub const COMPUTE_UNITS_ACCOUNT_FOUND: u32 = 3_013;

/// **What a creation burns besides its tries where it creates the
/// account, under the token program**: the associated token program asks
/// the token program for the account's length, has the system program
/// create it and the token program initialize it.
///
/// Measured on the build of the token program the recorded cases hold,
/// on each of their ninety-three mints: 11,917 where the payer is the
/// account's owner and 12,018 where it is another wallet; 4 less for
/// wrapped SOL; and 9 more where the account's address starts with the
/// byte the mint's or the payer's starts with, one address in 128. This
/// is the highest of them; the lowest is 114 under it.
///
/// **The highest measured, not the highest there is.** A program that
/// calls another finds each account it names by comparing addresses a
/// byte at a time, and each byte the account's address shares with the
/// start of its mint's, or of the payer's, is 9 units. The number counts
/// one byte. An address that shares two is one in 32,768 and burns 9
/// units more than this, three is one in eight million and 18; the same
/// holds of [`COMPUTE_UNITS_ACCOUNT_MADE_2022`] and of an address with
/// lamports. No number carries room for it: the units are the margin's,
/// whose share for one creation is 2,705 at the least, and a number
/// rounded up for one address in 32,768 would be charged to all of them.
/// What the rest of the transaction says of the owner and of the mint
/// lowers it, by two and three units for each mark.
pub const COMPUTE_UNITS_ACCOUNT_MADE: u32 = 12_027;

/// **The same under Token-2022**, where it moves with the mint: the
/// program reads the mint's extensions to size the account and to
/// initialize it, and of the 18,141 units a creation of one try burns for
/// a mint that carries its metadata, 5,336 are Token-2022's, against 449
/// of 13,518 for the token program.
///
/// Measured on each of the sixty-two Token-2022 mints of the recorded
/// cases, another wallet paying: 14,448 for a mint with no extension at
/// all and 16,620 for four with a transfer fee alone; 16,641 for a mint
/// with a metadata pointer and its metadata, 17,268 with a transfer fee
/// too, 17,273 with a transfer hook, 16,661, 17,270 and 18,774 for
/// others, 19,035 for two with eight extensions, a transfer fee and a
/// transfer hook among them, and 19,499 for two with ten, a pause, a
/// default state and the two that let its accounts take a confidential
/// state among them; 101 less where the
/// payer is the owner, and the same 9 more by the address's first byte.
/// This is the highest of them, and what a mint with fewer extensions is
/// declared at too: 2,867 over what the commonest of them burns, and
/// 5,060 over the mint with none, which burns 14,347 where the payer is
/// the owner.
///
/// **The heaviest recorded mint's number, and no ceiling.** `dad-tx` does
/// not read the mint. The program looks through a mint's extensions one
/// at a time for each one that sizes an account or sets it up, so what
/// it burns goes by which extensions the mint carries and by their
/// order. Measured on mints written from the recorded one with eight,
/// which burns 464 units under the number (`conformance/tests/token.rs`):
///
/// - the same eight in another order: from 518 units under it to 140
///   under;
/// - one, two and three extensions more, after the eight: 202 to 702
///   over it, and 1,188 in the order of those eleven that burnt the most;
/// - every extension a mint can carry, eighteen, a mint written for the
///   measure that the program cannot make: 2,399 to 4,127 over, by its
///   order;
/// - sixteen of them, the most a mint the chain holds can carry (not the
///   one that stops every transfer, which no pool trades, and not both
///   an interest rate and a scaled amount, which the program refuses
///   together), in the order of the eighteen that burnt the most: 2,812
///   over;
/// - a mint longer by its metadata: 2 units for each 250 bytes; at the
///   most a value's 16-bit length holds, 65,535 bytes, the eight 58 over
///   and the sixteen 3,336, the heaviest a chain can hold of those
///   measured. A module's proof writes mints of sixteen for the parts it
///   declares: their accounts burn 1,659 and 2,274 over, another wallet
///   paying.
///
/// The number carries no room for them, and the margin pays: it adds a
/// fifth of what the creation is declared at for the creation itself,
/// 4,201 units at one try, which is more than every mint written burns
/// over the number.
///
/// The number stays the recorded mint's because a limit is charged
/// whether it is burnt or not: 34 of the 62 recorded mints burn 2,867
/// units under it already, and five more than that, and room for a mint
/// no case holds would be declared by every creation under Token-2022.
///
/// The two token programs differ by more than half here: a number each.
pub const COMPUTE_UNITS_ACCOUNT_MADE_2022: u32 = 19_508;

/// **What a creation burns more where its address holds lamports and no
/// account**: somebody sent them there. The associated token program then
/// creates the account in three calls of the system program for one: it
/// sends what the lamports lack of the account's rent, allocates and
/// assigns. Measured under both token programs: 3,081 more where the
/// lamports are short of the rent, and 1,335 where they cover it and
/// nothing is sent. This is the first.
pub const COMPUTE_UNITS_ACCOUNT_FUNDED: u32 = 3_081;

/// **The margin over the sum of what the legs and the creations are
/// declared at.** It pays for everything a transaction burns that no
/// number declares:
///
/// - what a leg's model misses: a leg's number is its venue's model,
///   and a model misses;
/// - the instructions a transaction carries that the limit is not told
///   of: each one of the compute budget program, 150 units, and where it
///   wraps and unwraps SOL the transfer, 150, `sync_native`, 201, and
///   the `close_account` of the wrapped account, 118: 919 units with
///   three of the first. One more `sync_native` where a venue syncs the
///   wrapped account it pays. And where it closes a token account a sale
///   emptied, that `close_account`: 120 units under the token program,
///   and 1,466 to 2,029 under Token-2022 on the recorded mints, where
///   the program looks through the account's extensions first. All
///   measured (`conformance/tests/token.rs`);
/// - a Token-2022 mint that costs more than the heaviest recorded one
///   ([`COMPUTE_UNITS_ACCOUNT_MADE_2022`]), and an address that shares
///   two bytes with its mint's or the payer's
///   ([`COMPUTE_UNITS_ACCOUNT_MADE`]);
/// - a copy of the chain that was behind it ([`Creation`]).
///
/// The instructions are not counted one by one because they are small
/// against it and much the same in every transaction. The smallest
/// margin a transaction has is the fifth of the least a leg declares,
/// sent with no creation beside it: 4,000 units on 20,000, the least a
/// leg of the modules of this repository declares
/// (`conformance/tests/compute.rs`), over four times the 919. Beside
/// two creations that find their accounts at their first try the sum
/// is 29,026, and its fifth 5,805.
pub const COMPUTE_MARGIN_PERCENT: u32 = 20;

/// **One instruction that creates an associated token account if it is
/// not there**, as the compute limit counts it: what the instruction
/// meets at the account's address, and the address's bump, which is how
/// many addresses the associated token program tries
/// ([`COMPUTE_UNITS_A_TRY`]). It is made with its instruction, from the
/// same derivation and from what the caller holds at the address
/// ([`crate::ix::create_associated_account`]).
///
/// Every such instruction a transaction carries is one of these, also
/// the one that finds its account there: it burns some thousands of
/// units all the same, and a transaction that carries it and does not
/// declare it runs out of compute on chain.
///
/// The numbers are measured, not reasoned: each is what the associated
/// token program and the two token programs burn in the builds the
/// recorded cases hold, and the proof holds every creation it sends to
/// its number.
///
/// # A copy behind the chain
///
/// A creation is declared from the caller's copy of the address
/// ([`crate::ix::create_associated_account`]), and the chain can have
/// moved since. The instruction burns what it meets, and what was
/// declared for it is then short:
///
/// - said found, and the account was closed since: by 9,014 units under
///   the token program and up to 16,495 under Token-2022, the difference
///   between a creation that finds and one that creates;
/// - said found, and the address now holds lamports and no account: by
///   3,081 more than that;
/// - said made, and somebody sent the address lamports since: by 3,081.
///
/// Nothing is declared for that. The margin is a fifth of the whole sum.
/// A creation that finds its account brings 902 units of it, and one
/// that creates brings 2,705 under the token program at one try, 3,005
/// at two and 3,305 at three, and 4,201 at the least under Token-2022:
/// the third is within what its creation brings by itself under
/// Token-2022 and from three tries on, and short of it by up to 376
/// units at one try under the token program and 76 at two. That, and
/// the first two, are paid, if they are, by the margin of the legs and
/// by what a leg's number is over its burn. On the recorded pools, with
/// every swap of the proof declared from such a copy of one of its
/// accounts (`conformance/tests/compute.rs`, whose page gives each
/// module's count): said found and closed, the swaps of six modules of
/// thirteen end past their limit, from 1 of 107 to 184 of 204, by up to
/// 6,861 units, and none of the other modules', whose least room is
/// 1,110; said found and now lamports, those of ten modules, from 5 of
/// 79 to all, by up to 13,023; said made and now lamports, none, with
/// 5,836 units to spare at the least.
///
/// A copy can be behind on both accounts of a leg where the caller pays
/// in SOL and the venue takes wrapped SOL from a token account: the
/// transaction creates that account too, wraps into it and closes it
/// after the leg. With both said found and both gone, the swaps of ten
/// of the eleven modules whose venues take wrapped SOL so end past their
/// limit, from 1 of 6 to all, by up to 14,243 units; with lamports at
/// both, of all eleven, from 1 of 8 to all, by up to 20,405; with both
/// said made and lamports at both, none, with 4,893 units to spare at the
/// least. A transaction past its limit fails on chain with its fee paid.
///
/// A caller whose copy may be behind says [`Creation::Funded`] of the
/// address whatever the copy holds: it is the most a creation burns, and
/// it covers all three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Creation {
    /// The account is there: the instruction checks it and ends.
    Found { bump: u8 },
    /// Nothing is at the address, not a lamport: the instruction creates
    /// the account under `token_program`.
    Made { bump: u8, token_program: Address },
    /// Lamports are at the address and no account, and the instruction
    /// creates the account the longer way: the most a creation burns. A
    /// caller that does not hold the address says this one, for it could
    /// be any of the three; and so does one whose copy may be behind the
    /// chain.
    Funded { bump: u8, token_program: Address },
}

impl Creation {
    /// The bump of the account's address.
    pub const fn bump(&self) -> u8 {
        match *self {
            Creation::Found { bump }
            | Creation::Made { bump, .. }
            | Creation::Funded { bump, .. } => bump,
        }
    }

    /// How many addresses the associated token program tries: the bumps
    /// from 255 down to the account's, 1 to 256 of them.
    pub const fn tries(&self) -> u32 {
        256 - self.bump() as u32
    }

    /// **What the instruction is declared at**: what its kind burns
    /// besides its tries, at the highest measured, and
    /// [`COMPUTE_UNITS_A_TRY`] for each try. An account under a program
    /// that is not the token program is counted as Token-2022's, the
    /// higher of the two.
    pub fn units(&self) -> u32 {
        let made = |token_program: &Address| {
            if *token_program == TOKEN_PROGRAM {
                COMPUTE_UNITS_ACCOUNT_MADE
            } else {
                COMPUTE_UNITS_ACCOUNT_MADE_2022
            }
        };
        let besides_its_tries = match self {
            Creation::Found { .. } => COMPUTE_UNITS_ACCOUNT_FOUND,
            Creation::Made { token_program, .. } => made(token_program),
            Creation::Funded { token_program, .. } => {
                made(token_program) + COMPUTE_UNITS_ACCOUNT_FUNDED
            }
        };
        besides_its_tries + COMPUTE_UNITS_A_TRY * self.tries()
    }
}

/// **What a leg through a build no list names is declared at least over its
/// model** ([`LegUnits::unlisted`]): an upgrade's own overhead, as one more
/// event a swap.
pub const COMPUTE_UNITS_UNLISTED: u32 = 5_000;

/// What one leg brings to the compute limit
/// ([`dad_venue::Leg::compute_units`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegUnits {
    /// Declared by its venue's model.
    Model(u32),
    /// A leg that walks, declared from the turns its quote walked.
    Walked(u32),
    /// A leg its module could not declare: one that walks and was built
    /// without its quote's turns, or one of a venue that does not walk
    /// and declares the most a transaction has, or more. What it burns is
    /// not known, and the limit is the most there is.
    Unknown,
}

impl LegUnits {
    /// **What a leg brings**, from the leg, the request it was built for
    /// and its venue's descriptor.
    ///
    /// A leg of a venue that walks, built with the turns its quote walked
    /// ([`LegReq::walk_steps`]), was declared from those turns, however
    /// many. [`compute_limit`] refuses a transaction whose legs, with the
    /// margin, are declared past the most there is: the model then says
    /// the walk may not fit, and a transaction that runs out of compute
    /// costs its signer the fee. It is the model's refusal, not the
    /// program's: a walk a little past it can still run.
    ///
    /// Any other leg that declares the most a transaction has, or more,
    /// is one its module could not declare, and the rest are declared by
    /// a model.
    pub fn of(info: &Info, request: &LegReq, leg: &Leg) -> LegUnits {
        if info.kind == Kind::Walk && request.walk_steps.is_some() {
            LegUnits::Walked(leg.compute_units)
        } else if leg.compute_units >= COMPUTE_UNITS_MOST {
            LegUnits::Unknown
        } else {
            LegUnits::Model(leg.compute_units)
        }
    }

    /// **The leg of a venue whose program runs a build no list names**:
    /// what its model says, which knows another build, and a quarter of it
    /// and [`COMPUTE_UNITS_UNLISTED`] more. A build that takes less than
    /// it is declared costs its signer nothing but the priority of the
    /// difference; one that takes more, the whole fee.
    pub fn unlisted(self) -> LegUnits {
        let more = |units: u32| {
            let quarter = units.saturating_add(units / 4);
            quarter.saturating_add(COMPUTE_UNITS_UNLISTED)
        };
        match self {
            LegUnits::Model(units) => LegUnits::Model(more(units)),
            LegUnits::Walked(units) => LegUnits::Walked(more(units)),
            LegUnits::Unknown => LegUnits::Unknown,
        }
    }
}

/// Where a compute limit comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// The legs' models and the margin.
    Model,
    /// With a leg declared from the turns its quote walked.
    WalkSteps,
    /// With a leg whose turns nobody said: the most a transaction has.
    Ceiling,
}

impl Source {
    pub const fn label(self) -> &'static str {
        match self {
            Source::Model => "model",
            Source::WalkSteps => "walk_steps",
            Source::Ceiling => "ceiling",
        }
    }
}

/// **The compute limit of a transaction**: what its legs are declared at,
/// what each of the instructions it carries to create a token account is
/// declared at ([`Creation::units`]), and [`COMPUTE_MARGIN_PERCENT`] over
/// the sum.
///
/// `creations` is every such instruction the transaction carries, not
/// only the ones that create something: an instruction that finds its
/// account there burns too.
///
/// `Err(total)`: what is known is already past the most a transaction has.
/// A leg whose turns nobody said makes the limit the most there is:
/// under-declaring it fails the transaction at the signer's cost.
pub fn compute_limit(legs: &[LegUnits], creations: &[Creation]) -> Result<(u32, Source), u32> {
    let mut sum = 0u32;
    for creation in creations {
        sum = sum.saturating_add(creation.units());
    }
    let (mut walked, mut unknown) = (false, false);
    for leg in legs {
        match leg {
            LegUnits::Model(units) => sum = sum.saturating_add(*units),
            LegUnits::Walked(units) => {
                sum = sum.saturating_add(*units);
                walked = true;
            }
            LegUnits::Unknown => unknown = true,
        }
    }
    let total = u64::from(sum) * u64::from(100 + COMPUTE_MARGIN_PERCENT) / 100;
    let total = u32::try_from(total).unwrap_or(u32::MAX);
    if total > COMPUTE_UNITS_MOST {
        return Err(total);
    }
    Ok(if unknown {
        (COMPUTE_UNITS_MOST, Source::Ceiling)
    } else if walked {
        (total, Source::WalkSteps)
    } else {
        (total, Source::Model)
    })
}

/// What an account whose length nobody said is counted at: a token account
/// created in this transaction, a pool account the caller does not hold.
/// Not a measure: the place not to count zero. A token account is 165
/// bytes, or a few hundred with extensions.
pub const UNKNOWN_ACCOUNT_BYTES: u32 = 1_024;

/// A flat reserve over the total, for what the count does not see: an
/// account added after the build, one that grows between the build and the
/// landing.
pub const LOADED_BYTES_HEADROOM: u32 = 64 * 1_024;

/// The most a transaction may declare.
pub const LOADED_BYTES_MOST: u32 = 64 * 1_024 * 1_024;

/// The largest account there is: what a program nobody knows is counted
/// at, the one number that cannot be under the truth.
const LARGEST_ACCOUNT: u32 = 10 * 1_024 * 1_024;

/// **The programs this crate writes instructions for**, with the image the
/// runtime loads for each: the two token programs, the associated token
/// program, the system program and the compute budget program.
pub const IMAGES: [(Address, Image); 5] = [
    (TOKEN_PROGRAM, Image::Upgradeable(108_645)),
    (TOKEN_2022_PROGRAM, Image::Upgradeable(1_382_061)),
    (ASSOCIATED_TOKEN_PROGRAM, Image::Account(105_032)),
    (SYSTEM_PROGRAM, Image::Account(21)),
    (COMPUTE_BUDGET_PROGRAM, Image::Account(22)),
];

/// The image of one of [`IMAGES`]. `None` for any other program: a
/// venue's is its module's to say ([`dad_venue::Registry::image`]).
pub fn image(program: &Address) -> Option<Image> {
    IMAGES
        .iter()
        .find(|(known, _)| known == program)
        .map(|(_, image)| *image)
}

/// **The bytes the runtime loads to run `instructions`**: every account
/// the message names, once, at 64 bytes and its data; a program at its
/// whole image.
///
/// - `image_of` gives the image of a program the caller knows (a venue's,
///   from its registry); [`IMAGES`] answers for the ones this crate writes.
///   A program an instruction calls and nobody knows is counted at the
///   largest account there is.
/// - A program that is only named among an instruction's accounts (one the
///   venue's program calls in turn) is counted as a program only when
///   `image_of` knows it: nothing in an instruction says an account is
///   one, and the runtime loads its whole image all the same. A venue
///   declares the ones its instruction names
///   ([`dad_venue::Info::also_loads`]).
/// - `account_len` gives the length of an account the caller holds; any
///   other is counted at [`UNKNOWN_ACCOUNT_BYTES`].
/// - The instructions sysvar is made by the runtime for the transaction,
///   and is not loaded.
///
/// [`LOADED_BYTES_HEADROOM`] is added, and the result is at most
/// [`LOADED_BYTES_MOST`]. The payer counts also when no instruction names
/// it.
pub fn loaded_bytes<L, I>(
    payer: &Address,
    instructions: &[Instruction],
    account_len: L,
    image_of: I,
) -> u32
where
    L: Fn(&Address) -> Option<usize>,
    I: Fn(&Address) -> Option<Image>,
{
    loaded_bytes_with(&mut Vec::new(), payer, instructions, account_len, image_of)
}

/// **[`loaded_bytes`] in a buffer the caller keeps**: it is left holding
/// every account the message names, once each, in the order of their
/// bytes, so that its length is the message's keys.
pub fn loaded_bytes_with<L, I>(
    seen: &mut Vec<Address>,
    payer: &Address,
    instructions: &[Instruction],
    account_len: L,
    image_of: I,
) -> u32
where
    L: Fn(&Address) -> Option<usize>,
    I: Fn(&Address) -> Option<Image>,
{
    seen.clear();
    seen.reserve(
        1 + instructions
            .iter()
            .map(|ix| 1 + ix.accounts.len())
            .sum::<usize>(),
    );
    seen.push(*payer);
    for ix in instructions {
        seen.push(ix.program_id);
        seen.extend(ix.accounts.iter().map(|meta| meta.pubkey));
    }
    seen.sort_unstable_by(crate::message::by_bytes);
    seen.dedup();
    let mut total = LOADED_BYTES_HEADROOM;
    for key in seen.iter() {
        let bytes = if let Some(image) = image_of(key).or_else(|| image(key)) {
            image.loaded_bytes()
        } else if *key == INSTRUCTIONS_SYSVAR {
            0
        } else if instructions.iter().any(|ix| ix.program_id == *key) {
            Image::Upgradeable(LARGEST_ACCOUNT).loaded_bytes()
        } else {
            let len = account_len(key).map_or(UNKNOWN_ACCOUNT_BYTES, |len| {
                u32::try_from(len).unwrap_or(u32::MAX)
            });
            Image::LOADED_ACCOUNT_BASE.saturating_add(len)
        };
        total = total.saturating_add(bytes);
    }
    total.min(LOADED_BYTES_MOST)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ix;
    use solana_instruction::AccountMeta;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// No length held, and no image known.
    fn no_len(_: &Address) -> Option<usize> {
        None
    }

    fn no_image(_: &Address) -> Option<Image> {
        None
    }

    /// A creation that finds its account, at an address of `bump`.
    fn found(bump: u8) -> Creation {
        Creation::Found { bump }
    }

    /// One that creates it under the token program.
    fn made(bump: u8) -> Creation {
        Creation::Made {
            bump,
            token_program: TOKEN_PROGRAM,
        }
    }

    /// A leg of a build no list names is declared a quarter and 5,000
    /// more; one not known stays so.
    #[test]
    fn a_leg_of_a_build_not_listed_is_declared_more() {
        assert_eq!(LegUnits::Model(80_000).unlisted(), LegUnits::Model(105_000));
        assert_eq!(LegUnits::Walked(400).unlisted(), LegUnits::Walked(5_500));
        assert_eq!(LegUnits::Unknown.unlisted(), LegUnits::Unknown);
        let most = LegUnits::Model(u32::MAX).unlisted();
        assert_eq!(most, LegUnits::Model(u32::MAX));
    }

    /// The legs' units, what each creation burns, and a fifth more.
    #[test]
    fn the_compute_limit_is_the_legs_the_creations_and_a_fifth() {
        assert_eq!(compute_limit(&[], &[]), Ok((0, Source::Model)));
        // An account created at an address of one try: 12,027 and 1,500.
        assert_eq!(
            compute_limit(&[LegUnits::Model(130_000)], &[made(255)]),
            Ok(((130_000 + 13_527) * 6 / 5, Source::Model))
        );
        assert_eq!(
            compute_limit(&[LegUnits::Model(110_000), LegUnits::Model(110_000)], &[]),
            Ok((264_000, Source::Model))
        );
        // An account that is there is not free: 3,013 and its tries, two
        // here and five there. A leg alone is declared less than the same
        // leg beside the creations of its two accounts, both there.
        assert_eq!(
            compute_limit(&[LegUnits::Model(69_200)], &[]),
            Ok((83_040, Source::Model))
        );
        assert_eq!(
            compute_limit(&[LegUnits::Model(69_200)], &[found(254), found(251)]),
            Ok(((69_200 + 6_013 + 10_513) * 6 / 5, Source::Model))
        );
        // A leg declared from its turns says so, alone or with others.
        assert_eq!(
            compute_limit(&[LegUnits::Walked(48_000)], &[]),
            Ok((57_600, Source::WalkSteps))
        );
        assert_eq!(
            compute_limit(
                &[LegUnits::Model(110_000), LegUnits::Walked(281_200)],
                &[made(255), found(255)]
            ),
            Ok((
                (110_000 + 281_200 + 13_527 + 4_513) * 6 / 5,
                Source::WalkSteps
            ))
        );
        // The margin rounds down.
        assert_eq!(
            compute_limit(&[LegUnits::Model(4)], &[]),
            Ok((4, Source::Model))
        );
        assert_eq!(
            compute_limit(&[LegUnits::Model(5)], &[]),
            Ok((6, Source::Model))
        );
        assert_eq!(
            (COMPUTE_UNITS_MOST, COMPUTE_MARGIN_PERCENT),
            (1_400_000, 20)
        );
        assert_eq!(
            [Source::Model, Source::WalkSteps, Source::Ceiling].map(Source::label),
            ["model", "walk_steps", "ceiling"]
        );
    }

    /// **What a creation is declared at**: by what it meets at its
    /// account's address, by the token program where it creates, and
    /// 1,500 for each address tried on the way to the account's, the bumps
    /// from 255 down to its own.
    #[test]
    fn a_creation_is_declared_by_what_it_meets_and_by_its_bump() {
        assert_eq!(
            (
                COMPUTE_UNITS_A_TRY,
                COMPUTE_UNITS_ACCOUNT_FOUND,
                COMPUTE_UNITS_ACCOUNT_MADE,
                COMPUTE_UNITS_ACCOUNT_MADE_2022,
                COMPUTE_UNITS_ACCOUNT_FUNDED
            ),
            (1_500, 3_013, 12_027, 19_508, 3_081)
        );
        let under = |token_program: Address| {
            move |bump: u8| {
                (
                    Creation::Made {
                        bump,
                        token_program,
                    },
                    Creation::Funded {
                        bump,
                        token_program,
                    },
                )
            }
        };
        let (token, token_2022, nobodys) = (
            under(TOKEN_PROGRAM),
            under(TOKEN_2022_PROGRAM),
            under(key(9)),
        );
        // One try at bump 255, two at 254, 256 at bump 0.
        for (bump, tries) in [
            (255u8, 1u32),
            (254, 2),
            (251, 5),
            (247, 9),
            (1, 255),
            (0, 256),
        ] {
            let its_tries = 1_500 * tries;
            assert_eq!((found(bump).bump(), found(bump).tries()), (bump, tries));
            assert_eq!(found(bump).units(), 3_013 + its_tries);
            let (made, funded) = token(bump);
            assert_eq!((made.bump(), funded.bump()), (bump, bump));
            assert_eq!((made.tries(), funded.tries()), (tries, tries));
            assert_eq!(made.units(), 12_027 + its_tries);
            assert_eq!(funded.units(), 15_108 + its_tries);
            let (made, funded) = token_2022(bump);
            assert_eq!(made.units(), 19_508 + its_tries);
            assert_eq!(funded.units(), 22_589 + its_tries);
            // A program that is neither: the higher of the two.
            let (other_made, other_funded) = nobodys(bump);
            assert_eq!(
                (other_made.units(), other_funded.units()),
                (made.units(), funded.units())
            );
        }
    }

    /// **What a creation brings to the margin by itself, against
    /// lamports sent to its address since it was said created**: the
    /// fifth of its own number, and the 3,081 units the lamports cost.
    /// Under the token program the fifth is short of them at one try and
    /// at two, and covers them from three on; under Token-2022 it covers
    /// them at every bump.
    #[test]
    fn what_a_creation_brings_by_itself_does_not_always_pay_for_lamports_sent_since() {
        let fifth = |bump: u8, token_program: Address| {
            Creation::Made {
                bump,
                token_program,
            }
            .units()
                * COMPUTE_MARGIN_PERCENT
                / 100
        };
        assert_eq!(
            [255, 254, 253].map(|bump| fifth(bump, TOKEN_PROGRAM)),
            [2_705, 3_005, 3_305]
        );
        assert_eq!(fifth(255, TOKEN_2022_PROGRAM), 4_201);
        // What the lamports cost: a creation at an address that holds
        // some, over one at an address that holds none.
        let lamports = Creation::Funded {
            bump: 255,
            token_program: TOKEN_PROGRAM,
        }
        .units()
            - made(255).units();
        assert_eq!(lamports, COMPUTE_UNITS_ACCOUNT_FUNDED);
        assert!(fifth(254, TOKEN_PROGRAM) < lamports && lamports <= fifth(253, TOKEN_PROGRAM));
        assert!(lamports <= fifth(255, TOKEN_2022_PROGRAM));
        // And one that finds its account brings 902.
        assert_eq!(found(255).units() * COMPUTE_MARGIN_PERCENT / 100, 902);
    }

    /// A leg whose turns nobody said makes the limit the most there is,
    /// when the rest fits; what is known and does not fit is refused with
    /// its total, whatever is unknown.
    #[test]
    fn an_unknown_leg_is_the_ceiling_and_too_much_is_refused() {
        assert_eq!(
            compute_limit(&[LegUnits::Unknown], &[made(255), made(255)]),
            Ok((1_400_000, Source::Ceiling))
        );
        assert_eq!(
            compute_limit(&[LegUnits::Walked(100_000), LegUnits::Unknown], &[]),
            Ok((1_400_000, Source::Ceiling))
        );
        // 1,166,666 and a fifth is 1,399,999; one more unit is past.
        assert_eq!(
            compute_limit(&[LegUnits::Model(1_166_666)], &[]),
            Ok((1_399_999, Source::Model))
        );
        assert_eq!(
            compute_limit(&[LegUnits::Model(1_166_667)], &[]),
            Ok((1_400_000, Source::Model))
        );
        assert_eq!(
            compute_limit(&[LegUnits::Model(1_166_668)], &[]),
            Err(1_400_001)
        );
        assert_eq!(
            compute_limit(&[LegUnits::Walked(1_166_668), LegUnits::Unknown], &[]),
            Err(1_400_001)
        );
        // The creations count toward what does not fit as the legs do: a
        // leg that fits alone is refused beside an account that is there.
        assert_eq!(
            compute_limit(&[LegUnits::Model(1_166_667 - 4_513)], &[found(255)]),
            Ok((1_400_000, Source::Model))
        );
        assert_eq!(
            compute_limit(&[LegUnits::Model(1_166_668 - 4_513)], &[found(255)]),
            Err(1_400_001)
        );
        assert_eq!(
            compute_limit(&[LegUnits::Unknown], &[found(255); 259]),
            Err((259 * 4_513) * 6 / 5)
        );
        // Sums that do not fit a u32 are refused, not wrapped: wrapped,
        // each of these would be a small limit.
        assert_eq!(
            compute_limit(&[LegUnits::Model(u32::MAX), LegUnits::Model(2)], &[]),
            Err(u32::MAX)
        );
        assert_eq!(
            compute_limit(&[LegUnits::Walked(u32::MAX), LegUnits::Walked(2)], &[]),
            Err(u32::MAX)
        );
        // An account created at an address of 256 tries is 396,027 units;
        // 10,846 of them are past a u32.
        let most = made(0);
        assert_eq!(most.units(), 396_027);
        assert_eq!(
            compute_limit(&[LegUnits::Model(2)], &vec![most; 10_846]),
            Err(u32::MAX)
        );
        assert_eq!(
            compute_limit(&[LegUnits::Model(u32::MAX - 13_526)], &[made(255)]),
            Err(u32::MAX)
        );
    }

    /// Each account once, a program at its image, the rest at its length
    /// or at the reserve for one nobody said.
    #[test]
    fn loaded_bytes_count_each_account_once() {
        let (payer, mint, to) = (key(1), key(2), key(3));
        let instructions = [
            ix::create_associated_account(&payer, &payer, &mint, &TOKEN_PROGRAM, &())
                .unwrap()
                .0,
            ix::transfer(&payer, &to, 1),
        ];
        // The associated token program, the system program, the token
        // program: 64 and its bytes for an account that is a program, 164
        // and its data account for an upgradeable one.
        let programs = (64 + 105_032) + (64 + 21) + (164 + 108_645);
        // The payer, the account created, the mint, the transfer's target.
        let others = 4 * (64 + 1_024);
        assert_eq!(
            loaded_bytes(&payer, &instructions, no_len, no_image),
            64 * 1_024 + programs + others
        );
        // A length the caller holds replaces the reserve.
        let held = |k: &Address| (*k == mint).then_some(82usize);
        assert_eq!(
            loaded_bytes(&payer, &instructions, held, no_image),
            64 * 1_024 + programs + others - 1_024 + 82
        );
        // The payer counts with no instruction at all.
        assert_eq!(
            loaded_bytes(&payer, &[], no_len, no_image),
            64 * 1_024 + 64 + 1_024
        );
        assert_eq!(
            loaded_bytes(&payer, &[], |_| Some(0), no_image),
            64 * 1_024 + 64
        );
    }

    /// A program the caller knows is counted at its image, one of this
    /// crate's at its own, one nobody knows at the largest account there
    /// is; the instructions sysvar at nothing.
    #[test]
    fn a_program_is_its_image_and_an_unknown_one_the_largest() {
        let payer = key(1);
        let venue = key(9);
        let swap = Instruction {
            program_id: venue,
            accounts: vec![
                AccountMeta::new_readonly(INSTRUCTIONS_SYSVAR, false),
                AccountMeta::new_readonly(key(8), false),
            ],
            data: vec![],
        };
        let base = 64 * 1_024 + (64 + 1_024);
        // Unknown: 10 MiB, its 36-byte proxy and two accounts' 64 bytes.
        // The program `key(8)` is named as an account and called by no
        // instruction: an account like any other.
        assert_eq!(
            loaded_bytes(&payer, std::slice::from_ref(&swap), no_len, no_image),
            base + (164 + 10 * 1_024 * 1_024) + (64 + 1_024)
        );
        let known = |k: &Address| {
            if *k == venue {
                Some(Image::Upgradeable(1_700_205))
            } else if *k == key(8) {
                Some(Image::Account(74_800))
            } else {
                None
            }
        };
        assert_eq!(
            loaded_bytes(&payer, std::slice::from_ref(&swap), no_len, known),
            base + (164 + 1_700_205) + (64 + 74_800)
        );
        // The caller's word comes before this crate's.
        let transfer = [ix::transfer(&payer, &payer, 1)];
        assert_eq!(
            loaded_bytes(&payer, &transfer, no_len, no_image),
            base + 64 + 21
        );
        assert_eq!(
            loaded_bytes(&payer, &transfer, no_len, |k| (*k == SYSTEM_PROGRAM)
                .then_some(Image::Account(1_000))),
            base + 64 + 1_000
        );
        // Past the most a transaction declares: the most.
        let heavy: Vec<Instruction> = (10..20)
            .map(|n| Instruction {
                program_id: key(n),
                accounts: vec![],
                data: vec![],
            })
            .collect();
        assert_eq!(
            loaded_bytes(&payer, &heavy, no_len, no_image),
            64 * 1_024 * 1_024
        );
        assert_eq!(
            loaded_bytes(&payer, &heavy[..6], no_len, no_image),
            base + 6 * (164 + 10 * 1_024 * 1_024)
        );
        // A length past a u32 does not wrap: 2³² bytes are not zero.
        assert_eq!(
            loaded_bytes(&payer, &[], |_| Some(u32::MAX as usize + 1), no_image),
            64 * 1_024 * 1_024
        );
        // A program an instruction calls is a program whatever length the
        // caller holds for its address: the 36 bytes are its proxy's.
        assert_eq!(
            loaded_bytes(&payer, std::slice::from_ref(&swap), |_| Some(36), no_image),
            64 * 1_024 + (64 + 36) + (164 + 10 * 1_024 * 1_024) + (64 + 36)
        );
    }

    /// **A leg's units, read off the leg**: one of a venue that walks and
    /// was told its quote's turns is walked, any other that declares the
    /// most a transaction has is unknown, the rest are their venue's
    /// model.
    #[test]
    fn a_legs_units_are_read_off_the_leg() {
        use dad_venue::{Inverse, Mode, PinsOutput, SignerBound, VenueId, Walk};
        const fn info(kind: Kind) -> Info {
            Info {
                id: VenueId(200),
                name: "Example",
                label: "Example",
                aliases: &[],
                program: Address::new_from_array([9; 32]),
                image: Image::Account(1),
                also_loads: &[],
                kind,
                inverse: Inverse::Closed,
                pins_output: PinsOutput {
                    buy: true,
                    sell: true,
                },
                signer_bound_output: SignerBound::NEITHER,
                watch: &[],
                proved: &[],
                words: dad_venue::Words::OF_ITS_KIND,
            }
        }
        static WALKS: Info = info(Kind::Walk);
        static CURVE: Info = info(Kind::Curve);
        let request = |walk_steps: Option<u16>| LegReq {
            trader: key(1),
            recipient: key(1),
            payer: key(1),
            input: key(2),
            output: key(3),
            amount_in: 1,
            amount_out: 1,
            slippage_bps: 0,
            mode: Mode::ExactIn,
            walk_steps,
            walk: Walk::WIDEST,
        };
        let leg = |compute_units: u32| Leg {
            swap: ix::transfer(&key(1), &key(2), 1),
            amount_in_at: None,
            amount_in_mask: None,
            source: key(4),
            destination: key(5),
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: Vec::new(),
            payer_rent: 0,
            rent_ahead: 0,
            compute_units,
        };
        assert_eq!(
            LegUnits::of(&WALKS, &request(Some(4)), &leg(90_400)),
            LegUnits::Walked(90_400)
        );
        assert_eq!(
            LegUnits::of(&WALKS, &request(None), &leg(1_400_000)),
            LegUnits::Unknown
        );
        // A walk of many turns is declared from them all the same: what
        // it adds up to is known, and with its margin is past what a
        // transaction has. It is refused, where a leg nobody could
        // declare is sent with the most there is.
        for declared in [1_400_000, 1_400_001, 4_288_000] {
            let walked = LegUnits::of(&WALKS, &request(Some(400)), &leg(declared));
            assert_eq!(walked, LegUnits::Walked(declared));
            assert_eq!(
                compute_limit(&[walked], &[]),
                Err((u64::from(declared) * 120 / 100) as u32)
            );
        }
        // The most turns a walk of 48,000 units and 10,600 a turn is sent
        // with, alone in a transaction that carries no creation: 105,
        // where a fifth more is still under the most there is. The
        // creations of the leg's two token accounts take a turn off where
        // both find their accounts, at one try each (9,026 units), and so
        // does one that creates its account (13,527): 104. One of each
        // takes two: 103.
        let turns =
            |n: u32| LegUnits::of(&WALKS, &request(Some(n as u16)), &leg(48_000 + 10_600 * n));
        assert_eq!(
            compute_limit(&[turns(105)], &[]),
            Ok((1_393_200, Source::WalkSteps))
        );
        assert_eq!(compute_limit(&[turns(106)], &[]), Err(1_405_920));
        let both_there = [found(255), found(255)];
        assert_eq!(
            compute_limit(&[turns(104)], &both_there),
            Ok((1_391_311, Source::WalkSteps))
        );
        assert_eq!(compute_limit(&[turns(105)], &both_there), Err(1_404_031));
        assert_eq!(
            compute_limit(&[turns(104)], &[made(255)]),
            Ok((1_396_712, Source::WalkSteps))
        );
        assert_eq!(compute_limit(&[turns(105)], &[made(255)]), Err(1_409_432));
        let one_of_each = [made(255), found(255)];
        assert_eq!(
            compute_limit(&[turns(103)], &one_of_each),
            Ok((1_389_408, Source::WalkSteps))
        );
        assert_eq!(compute_limit(&[turns(104)], &one_of_each), Err(1_402_128));
        // A venue that walks and declares a number of its own without the
        // turns, and one that does not walk.
        assert_eq!(
            LegUnits::of(&WALKS, &request(None), &leg(1_399_999)),
            LegUnits::Model(1_399_999)
        );
        for turns in [None, Some(4)] {
            assert_eq!(
                LegUnits::of(&CURVE, &request(turns), &leg(110_000)),
                LegUnits::Model(110_000)
            );
            // A venue that does not walk has no turns to be declared
            // from: the most there is, is still "not known".
            assert_eq!(
                LegUnits::of(&CURVE, &request(turns), &leg(1_400_000)),
                LegUnits::Unknown
            );
        }
        // The limit of a leg nobody could declare is the most there is,
        // not a refusal.
        let unknown = LegUnits::of(&WALKS, &request(None), &leg(1_400_000));
        assert_eq!(
            compute_limit(&[unknown], &[made(255)]),
            Ok((1_400_000, Source::Ceiling))
        );
    }

    /// The five programs this crate writes instructions for, at the sizes
    /// mainnet holds: a program's data account for the upgradeable ones,
    /// the account itself for the others.
    #[test]
    fn the_images_are_the_ones_mainnet_holds() {
        let sizes: Vec<(String, Image)> = IMAGES
            .iter()
            .map(|(program, image)| (program.to_string(), *image))
            .collect();
        assert_eq!(
            sizes,
            vec![
                (
                    "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA".to_string(),
                    Image::Upgradeable(108_645)
                ),
                (
                    "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb".to_string(),
                    Image::Upgradeable(1_382_061)
                ),
                (
                    "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL".to_string(),
                    Image::Account(105_032)
                ),
                (
                    "11111111111111111111111111111111".to_string(),
                    Image::Account(21)
                ),
                (
                    "ComputeBudget111111111111111111111111111111".to_string(),
                    Image::Account(22)
                ),
            ]
        );
        for (program, known) in IMAGES {
            assert_eq!(image(&program), Some(known));
        }
        assert_eq!(image(&key(9)), None);
    }

    /// **A buffer kept across messages counts what a new one counts**,
    /// and is left holding the message's keys, each once.
    #[test]
    fn loaded_bytes_in_a_kept_buffer_are_a_new_ones() {
        let (payer, to) = (key(1), key(2));
        let messages = [
            vec![ix::transfer(&payer, &to, 1)],
            vec![ix::sync_native(&TOKEN_PROGRAM, &key(3))],
            vec![ix::transfer(&payer, &to, 1), ix::transfer(&to, &key(4), 2)],
        ];
        let mut kept = Vec::new();
        for _ in 0..2 {
            for instructions in &messages {
                let fresh = loaded_bytes(&payer, instructions, no_len, no_image);
                let again = loaded_bytes_with(&mut kept, &payer, instructions, no_len, no_image);
                assert_eq!(again, fresh);
                assert_eq!(kept.len(), crate::message::keys(&payer, instructions));
            }
        }
    }
}
