//! **The program's accounts**, decoded without panicking: a pair's, the
//! program's own, a staked SOL's rate, USDC's, and a price of Pyth's.
//!
//! The program writes a number as its units and its power of ten. Every
//! field here has one power the program takes: another is an account the
//! module does not know.

use dad_venue::Address;

/// The power of ten of each kind of number: a price, a rate and an amount of
/// what backs hyUSD; an amount of hyUSD or of a leveraged token; a fee.
const NINE: i8 = -9;
const SIX: i8 = -6;
const FOUR: i8 = -4;

fn word(data: &[u8], at: usize) -> Option<u64> {
    data.get(at..)?
        .first_chunk()
        .copied()
        .map(u64::from_le_bytes)
}

fn address(data: &[u8], at: usize) -> Option<Address> {
    data.get(at..)?
        .first_chunk()
        .copied()
        .map(Address::new_from_array)
}

/// The number at `at`, of `power`.
fn number(data: &[u8], at: usize, power: i8) -> Option<u64> {
    let units = word(data, at)?;
    (*data.get(at + 8)? as i8 == power).then_some(units)
}

/// A flag, which is no other byte than 0 or 1.
fn flag(data: &[u8], at: usize) -> Option<bool> {
    match data.get(at)? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// Whether `data` is an account of `kind` and `len`.
fn is(data: &[u8], kind: &[u8; 8], len: usize) -> bool {
    data.len() == len && data.starts_with(kind)
}

/// **A limit of what an epoch trades**, in hyUSD, and what it traded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volume {
    pub limit: u64,
    pub traded: u64,
}

/// **The fee of a leveraged token**, in ten-thousandths, as it is minted and
/// as it is redeemed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fee {
    pub mint: u64,
    pub redeem: u64,
}

/// **What the program counts of what backs hyUSD**: of one pair, or of the
/// staked SOL together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Terms {
    /// The account of Pyth's price of it, how many seconds one stands, and
    /// how wide it may be, in billionths of the price.
    pub oracle: Address,
    pub stands: u64,
    pub widest: u64,
    /// The hyUSD minted on it.
    pub stable: u64,
    /// The ratio of what backs hyUSD to it, in billionths, under which no
    /// more is minted.
    pub threshold: u64,
    /// The fees of its leveraged token: over 1.35 of that ratio, over 1.2,
    /// and under.
    pub fees: [Fee; 3],
    /// What the pool of who stakes hyUSD still owes it.
    pub owed: u64,
    /// The epoch its yield was last taken in: it trades in no other.
    pub harvested: u64,
    /// The hyUSD that is never redeemed.
    pub floor: u64,
    /// The most its leveraged token may be worth, in billionths of a dollar.
    pub cap: Option<u64>,
    /// What an epoch mints and redeems at most, and that epoch.
    pub minted: Volume,
    pub redeemed: Volume,
    pub epoch: u64,
    pub paused: bool,
}

fn volumes(data: &[u8], at: usize) -> Option<(Volume, Volume, u64)> {
    let of = |at| {
        Some(Volume {
            limit: number(data, at, SIX)?,
            traded: number(data, at + 9, SIX)?,
        })
    };
    Some((of(at)?, of(at + 18)?, word(data, at + 54)?))
}

fn fees(data: &[u8], at: usize) -> Option<[Fee; 3]> {
    let of = |at| {
        Some(Fee {
            mint: number(data, at, FOUR)?,
            redeem: number(data, at + 9, FOUR)?,
        })
    };
    Some([of(at)?, of(at + 18)?, of(at + 36)?])
}

/// **The account of a pair**: one token, its leveraged token and the hyUSD
/// minted on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    pub mint: Address,
    /// The number of Pyth's price of it.
    pub feed: [u8; 32],
    pub terms: Terms,
}

impl Pair {
    pub const KIND: [u8; 8] = [251, 244, 72, 181, 40, 119, 232, 48];
    pub const LEN: usize = 405;

    pub fn decode(data: &[u8]) -> Option<Pair> {
        if !is(data, &Pair::KIND, Pair::LEN) {
            return None;
        }
        let (minted, redeemed, epoch) = volumes(data, 314)?;
        Some(Pair {
            mint: address(data, 8)?,
            feed: address(data, 76)?.to_bytes(),
            terms: Terms {
                oracle: address(data, 44)?,
                stands: word(data, 108)?,
                widest: number(data, 116, NINE)?,
                stable: number(data, 134, SIX)?,
                threshold: number(data, 125, NINE)?,
                fees: fees(data, 187)?,
                owed: number(data, 296, SIX)?,
                harvested: word(data, 161)?,
                floor: number(data, 305, SIX)?,
                cap: Some(number(data, 287, NINE)?),
                minted,
                redeemed,
                epoch,
                paused: flag(data, 286)?,
            },
        })
    }
}

/// **The program's own account**: what stops every pair, and the numbers of
/// the staked SOL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hylo {
    pub stopped: bool,
    /// The SOL the staked SOL it holds are worth, in lamports, and the epoch
    /// it was counted in.
    pub sol: u64,
    pub counted: u64,
    /// What a swap of one staked SOL for the other is charged, in
    /// ten-thousandths.
    pub swap_fee: u64,
    pub terms: Terms,
}

impl Hylo {
    pub const KIND: [u8; 8] = [114, 161, 169, 210, 204, 175, 149, 174];
    pub const LEN: usize = 639;
    /// The hyUSD on staked SOL that is never redeemed, a constant of the
    /// program.
    const FLOOR: u64 = 100_000;

    pub fn decode(data: &[u8]) -> Option<Hylo> {
        if !is(data, &Hylo::KIND, Hylo::LEN) {
            return None;
        }
        let (minted, redeemed, epoch) = volumes(data, 499)?;
        Some(Hylo {
            stopped: flag(data, 478)?,
            sol: number(data, 312, NINE)?,
            counted: word(data, 304)?,
            swap_fee: number(data, 424, FOUR)?,
            terms: Terms {
                oracle: address(data, 392)?,
                stands: word(data, 206)?,
                widest: number(data, 383, NINE)?,
                stable: number(data, 433, SIX)?,
                threshold: number(data, 365, NINE)?,
                fees: fees(data, 250)?,
                owed: number(data, 489, SIX)?,
                harvested: word(data, 321)?,
                floor: Hylo::FLOOR,
                cap: None,
                minted,
                redeemed,
                epoch,
                paused: flag(data, 479)?,
            },
        })
    }
}

/// **What a staked SOL is worth**, in billionths of a SOL, and the epoch it
/// was read in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Staked {
    pub mint: Address,
    pub worth: u64,
    pub epoch: u64,
}

impl Staked {
    pub const KIND: [u8; 8] = [125, 135, 217, 151, 122, 202, 138, 59];
    pub const LEN: usize = 211;

    pub fn decode(data: &[u8]) -> Option<Staked> {
        if !is(data, &Staked::KIND, Staked::LEN) {
            return None;
        }
        Some(Staked {
            mint: address(data, 8)?,
            worth: number(data, 122, NINE)?,
            epoch: word(data, 131)?,
        })
    }
}

/// **The account of USDC's pair**, which mints hyUSD one for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usdc {
    pub stands: u64,
    pub widest: u64,
    /// How far from a dollar USDC may be, in billionths.
    pub off: u64,
    /// The hyUSD minted on it.
    pub stable: u64,
    pub fee: Fee,
    /// The USDC no redemption takes.
    pub reserve: u64,
    pub paused: bool,
}

impl Usdc {
    pub const KIND: [u8; 8] = [130, 97, 194, 78, 22, 254, 137, 107];
    pub const LEN: usize = 173;

    pub fn decode(data: &[u8]) -> Option<Usdc> {
        if !is(data, &Usdc::KIND, Usdc::LEN) {
            return None;
        }
        Some(Usdc {
            stands: word(data, 19)?,
            widest: number(data, 27, NINE)?,
            off: number(data, 46, NINE)?,
            stable: number(data, 36, SIX)?,
            fee: Fee {
                mint: number(data, 10, FOUR)?,
                redeem: number(data, 55, FOUR)?,
            },
            reserve: number(data, 82, SIX)?,
            paused: flag(data, 45)?,
        })
    }
}

/// **A price of Pyth's**, in billionths of a dollar, and how far either side
/// it may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Price {
    pub feed: [u8; 32],
    pub price: u64,
    pub either_side: u64,
    /// When it was made, in seconds, and the slot it was posted in.
    pub made: u64,
    pub posted: u64,
}

impl Price {
    pub const KIND: [u8; 8] = [34, 241, 35, 99, 157, 126, 244, 205];
    /// The byte that says every signature was checked.
    const WHOLE: u8 = 1;

    /// `None` for one not wholly checked, one that is not over nothing, and
    /// one whose power of ten the program does not take.
    pub fn decode(data: &[u8]) -> Option<Price> {
        if !data.starts_with(&Price::KIND) || *data.get(40)? != Price::WHOLE {
            return None;
        }
        let power = i32::from_le_bytes(*data.get(89..)?.first_chunk()?);
        let scale = match power {
            -9..=-2 => 10u64.pow(9u32.checked_sub(power.unsigned_abs())?),
            _ => return None,
        };
        let over_nothing = |at| {
            let signed = i64::from_le_bytes(word(data, at)?.to_le_bytes());
            u64::try_from(signed).ok().filter(|value| *value != 0)
        };
        Some(Price {
            feed: address(data, 41)?.to_bytes(),
            price: over_nothing(73)?.checked_mul(scale)?,
            either_side: word(data, 81)?.checked_mul(scale)?,
            made: over_nothing(93)?,
            posted: word(data, 125)?,
        })
    }

    /// **Whether the program takes it** at `now`, in seconds, and `slot`:
    /// not made more than `stands` seconds ago, nor posted more than as many
    /// slots of a fifth of a second, and no wider than `widest`.
    pub fn taken(&self, now: i64, slot: u64, stands: u64, widest: u64) -> bool {
        let fresh =
            u64::try_from(now).is_ok_and(|now| now != 0 && self.made.saturating_add(stands) >= now);
        let posted = slot
            .checked_sub(self.posted)
            .is_some_and(|slots| slots <= stands.saturating_mul(5));
        let wide = u128::from(self.either_side) * 1_000_000_000 / u128::from(self.price);
        fresh && posted && wide <= u128::from(widest)
    }
}
