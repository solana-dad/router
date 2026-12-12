//! **What an account costs to keep.**
//!
//! An account is rent-exempt when its lamports cover its data and the 128
//! bytes the runtime counts on top, at the rate of the `Rent` sysvar. A
//! swap pays that for every account it creates, and gets it back when one
//! is closed.

use dad_venue::{Accounts, Held};

use crate::address::RENT_SYSVAR;

/// The bytes the runtime counts on top of every account's data.
pub const ACCOUNT_OVERHEAD: u64 = 128;

/// The highest rate mainnet has charged for a byte. Where the caller does
/// not hold the `Rent` sysvar it is what is assumed of mainnet: an
/// allowance is a ceiling, so the assumption errs on the side that lands.
/// And a copy of the sysvar that says more is not mainnet's, and is given
/// no rate ([`lamports_per_byte`]).
pub const LAMPORTS_PER_BYTE_CEILING: u64 = 6_960;

/// The length of the `Rent` sysvar: the rate, the threshold, one more byte.
const SYSVAR_LEN: usize = 17;

/// The lamports that make an account of `len` bytes rent-exempt at
/// `lamports_per_byte`.
pub const fn exempt(len: usize, lamports_per_byte: u64) -> u64 {
    ACCOUNT_OVERHEAD
        .saturating_add(len as u64)
        .saturating_mul(lamports_per_byte)
}

/// **Why a `Rent` sysvar gives no rate** ([`rate`]). The three call for
/// three different things of whoever runs a router: a copy that is not
/// the sysvar's bytes is read again; a threshold this crate does not
/// read is a change of the chain's to follow; and a rate above the
/// ceiling is a wrong copy, or a constant here that mainnet has passed
/// and that is to be raised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoRate {
    /// The bytes are not the sysvar's: they are not as long as it is.
    NotTheSysvar,
    /// The threshold is neither of the two the runtime computes without
    /// floating point, one and two.
    Threshold,
    /// The rate is above [`LAMPORTS_PER_BYTE_CEILING`], the highest
    /// mainnet has charged.
    AboveTheCeiling,
}

impl NoRate {
    /// The reason in fixed words, one sentence each: what a leg that is
    /// declined for want of a rate says.
    pub const fn reason(self) -> &'static str {
        match self {
            NoRate::NotTheSysvar => "the Rent sysvar does not read",
            NoRate::Threshold => "the Rent sysvar's threshold is neither one nor two",
            NoRate::AboveTheCeiling => {
                "the Rent sysvar's rate is above the highest mainnet has charged, \
                 LAMPORTS_PER_BYTE_CEILING"
            }
        }
    }
}

/// **What a byte costs to keep rent-exempt, or why the sysvar does not
/// say**, from the bytes of the `Rent` sysvar: its rate times its
/// threshold. No rate for bytes that are not the sysvar's, for a
/// threshold other than the two the runtime computes without floating
/// point (one, and two), and for a rate above
/// [`LAMPORTS_PER_BYTE_CEILING`], however the sysvar spells it: 3,480 at
/// a threshold of two is 6,960, and is read; 3,481 is not. The one reader
/// of those bytes: [`lamports_per_byte`] is this, without the reason.
///
/// A rate is not only budgeted at: lamports move by it. Where a venue's
/// program takes rent from the wallet that signs a swap and another
/// wallet pays, a leg has the payer send the venue's account what it
/// lacks ahead of the swap. That number is counted at this rate, and the
/// program keeps what it is sent: a caller's wrong copy of the sysvar
/// would have the payer send what the copy says, at whatever rate it
/// says, to an account that lacks nothing. So the bound is here, in the
/// one function that reads the sysvar's bytes, and not in a second one a
/// module could forget to call. A copy above the highest rate mainnet has
/// charged is not mainnet's sysvar, and every reader declines it as it
/// declines bytes that do not read: the most a wrong copy can move is
/// counted at that rate.
///
/// If mainnet ever charges more than the constant, its own sysvar gives
/// no rate here, and whatever needs one is declined until the constant is
/// raised: the failure that moves nothing. It is declined for
/// [`NoRate::AboveTheCeiling`], and not as a sysvar that does not read:
/// the sysvar reads, and the constant is stale.
pub fn rate(rent_sysvar: &[u8]) -> Result<u64, NoRate> {
    if rent_sysvar.len() != SYSVAR_LEN {
        return Err(NoRate::NotTheSysvar);
    }
    let word = |at: usize| -> Option<[u8; 8]> { rent_sysvar.get(at..at + 8)?.try_into().ok() };
    let (Some(written), Some(threshold)) = (word(0), word(8)) else {
        return Err(NoRate::NotTheSysvar);
    };
    let written = u64::from_le_bytes(written);
    // The threshold is an `f64`. It is compared as bytes: no floating point
    // decides an amount of lamports.
    const ONE: [u8; 8] = 1.0f64.to_le_bytes();
    const TWO: [u8; 8] = 2.0f64.to_le_bytes();
    let per_byte = match threshold {
        ONE => written,
        // Twice a number that does not fit is above any ceiling.
        TWO => written.checked_mul(2).ok_or(NoRate::AboveTheCeiling)?,
        _ => return Err(NoRate::Threshold),
    };
    if per_byte > LAMPORTS_PER_BYTE_CEILING {
        return Err(NoRate::AboveTheCeiling);
    }
    Ok(per_byte)
}

/// **What a byte costs to keep rent-exempt**, from the bytes of the `Rent`
/// sysvar: [`rate`], and `None` where the sysvar gives none, for whichever
/// reason.
pub fn lamports_per_byte(rent_sysvar: &[u8]) -> Option<u64> {
    rate(rent_sysvar).ok()
}

/// **The rate to budget rent at, or why there is none.**
///
/// - The caller holds the `Rent` sysvar: its rate ([`rate`]).
/// - The caller does not hold it: [`LAMPORTS_PER_BYTE_CEILING`].
/// - The caller holds a sysvar that gives no rate, bytes that do not read
///   or a rate above the ceiling: the reason. What the caller holds is not
///   mainnet's sysvar, and the ceiling does not stand in for it: there is
///   nothing to budget at.
pub fn rate_or_ceiling(accounts: &dyn Accounts) -> Result<u64, NoRate> {
    match accounts.get(&RENT_SYSVAR) {
        Held::Present(rent) => rate(&rent.data),
        Held::Absent | Held::NotHeld => Ok(LAMPORTS_PER_BYTE_CEILING),
    }
}

/// **The rate to budget rent at**: [`rate_or_ceiling`], and `None` where
/// the sysvar the caller holds gives no rate, for whichever reason.
pub fn lamports_per_byte_or_ceiling(accounts: &dyn Accounts) -> Option<u64> {
    rate_or_ceiling(accounts).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_venue::{Account, Address};
    use std::collections::HashMap;
    use std::sync::Arc;

    fn sysvar(rate: u64, threshold: f64) -> Vec<u8> {
        let mut d = rate.to_le_bytes().to_vec();
        d.extend_from_slice(&threshold.to_le_bytes());
        d.push(50);
        d
    }

    /// One rate spelled the two ways the runtime reads without floating
    /// point: 3,480 at a threshold of two is 6,960 at a threshold of one.
    /// The same 165-byte token account costs 2,039,280 lamports at 6,960 a
    /// byte and 1,488,440 at 5,080.
    #[test]
    fn the_rate_is_the_sysvars_rate_times_its_threshold() {
        assert_eq!(lamports_per_byte(&sysvar(3_480, 2.0)), Some(6_960));
        assert_eq!(lamports_per_byte(&sysvar(6_960, 1.0)), Some(6_960));
        assert_eq!(lamports_per_byte(&sysvar(5_080, 1.0)), Some(5_080));
        assert_eq!(exempt(165, 6_960), 2_039_280);
        assert_eq!(exempt(165, 5_080), 1_488_440);
        assert_eq!(exempt(0, 5_080), 128 * 5_080);
        // No length and no rate wrap.
        assert_eq!(exempt(usize::MAX, 2), u64::MAX);
        assert_eq!(exempt(1, u64::MAX), u64::MAX);
    }

    /// **A copy of the sysvar above the highest rate mainnet has charged
    /// gives no rate**, in either spelling. The ceiling itself is read; a
    /// lamport more is not, and neither is any rate past it.
    #[test]
    fn a_rate_above_the_ceiling_is_not_mainnets() {
        assert_eq!(LAMPORTS_PER_BYTE_CEILING, 6_960);
        assert_eq!(lamports_per_byte(&sysvar(6_959, 1.0)), Some(6_959));
        assert_eq!(lamports_per_byte(&sysvar(6_960, 1.0)), Some(6_960));
        assert_eq!(lamports_per_byte(&sysvar(6_961, 1.0)), None);
        // At a threshold of two the rate is twice the number written:
        // the bound is on the rate, not on the number.
        assert_eq!(lamports_per_byte(&sysvar(3_480, 2.0)), Some(6_960));
        assert_eq!(lamports_per_byte(&sysvar(3_481, 2.0)), None);
        assert_eq!(lamports_per_byte(&sysvar(6_960, 2.0)), None);
        assert_eq!(lamports_per_byte(&sysvar(1_000_000_000, 1.0)), None);
        assert_eq!(lamports_per_byte(&sysvar(u64::MAX, 1.0)), None);
        assert_eq!(lamports_per_byte(&sysvar(u64::MAX, 2.0)), None);
    }

    /// **A sysvar that gives no rate says why**, and each of the three
    /// reasons in words of its own. [`lamports_per_byte`] and
    /// [`lamports_per_byte_or_ceiling`] are the same readings without the
    /// reason.
    #[test]
    fn a_sysvar_that_gives_no_rate_says_why() {
        let held = |data: Vec<u8>| -> HashMap<Address, Account> {
            [(
                RENT_SYSVAR,
                Account {
                    data: Arc::from(data),
                    owner: Address::default(),
                    lamports: 1,
                },
            )]
            .into()
        };
        let good = sysvar(5_080, 1.0);
        let mut long = good.clone();
        long.push(0);
        for (bytes, read) in [
            (good.clone(), Ok(5_080)),
            (sysvar(6_960, 1.0), Ok(6_960)),
            (sysvar(3_480, 2.0), Ok(6_960)),
            // Not the sysvar's bytes: none, one short, one long.
            (Vec::new(), Err(NoRate::NotTheSysvar)),
            (good[..16].to_vec(), Err(NoRate::NotTheSysvar)),
            (long, Err(NoRate::NotTheSysvar)),
            // A threshold the runtime needs floating point for, whatever
            // the number written beside it.
            (sysvar(5_080, 1.5), Err(NoRate::Threshold)),
            (sysvar(5_080, 0.0), Err(NoRate::Threshold)),
            (sysvar(u64::MAX, 1.5), Err(NoRate::Threshold)),
            // A rate above the ceiling, in either spelling, and one that
            // does not fit a number.
            (sysvar(6_961, 1.0), Err(NoRate::AboveTheCeiling)),
            (sysvar(3_481, 2.0), Err(NoRate::AboveTheCeiling)),
            (sysvar(1_000_000_000, 1.0), Err(NoRate::AboveTheCeiling)),
            (sysvar(u64::MAX, 1.0), Err(NoRate::AboveTheCeiling)),
            (sysvar(u64::MAX, 2.0), Err(NoRate::AboveTheCeiling)),
        ] {
            assert_eq!(rate(&bytes), read, "{bytes:?}");
            assert_eq!(lamports_per_byte(&bytes), read.ok(), "{bytes:?}");
            let holding = held(bytes.clone());
            assert_eq!(rate_or_ceiling(&holding), read, "{bytes:?}");
            assert_eq!(
                lamports_per_byte_or_ceiling(&holding),
                read.ok(),
                "{bytes:?}"
            );
        }
        // Not held, the ceiling stands in, and there is no reason to give.
        assert_eq!(rate_or_ceiling(&()), Ok(LAMPORTS_PER_BYTE_CEILING));
        // The words: the sysvar that does not read keeps the ones it had,
        // and the ceiling's name the constant to raise.
        assert_eq!(
            NoRate::NotTheSysvar.reason(),
            "the Rent sysvar does not read"
        );
        assert_eq!(
            NoRate::Threshold.reason(),
            "the Rent sysvar's threshold is neither one nor two"
        );
        assert_eq!(
            NoRate::AboveTheCeiling.reason(),
            "the Rent sysvar's rate is above the highest mainnet has charged, \
             LAMPORTS_PER_BYTE_CEILING"
        );
    }

    #[test]
    fn bytes_that_are_not_the_sysvar_have_no_rate() {
        let good = sysvar(5_080, 1.0);
        assert_eq!(lamports_per_byte(&[]), None);
        // One byte short, and one byte long.
        assert_eq!(lamports_per_byte(&good[..16]), None);
        let mut long = good.clone();
        long.push(0);
        assert_eq!(lamports_per_byte(&long), None);
        // A threshold the runtime needs floating point for is not
        // multiplied by a guess.
        assert_eq!(lamports_per_byte(&sysvar(5_080, 1.5)), None);
        assert_eq!(lamports_per_byte(&sysvar(5_080, 0.0)), None);
        assert_eq!(lamports_per_byte(&sysvar(u64::MAX, 2.0)), None);
    }

    #[test]
    fn a_budget_falls_back_to_the_ceiling_only_where_nothing_is_held() {
        assert_eq!(
            lamports_per_byte_or_ceiling(&()),
            Some(LAMPORTS_PER_BYTE_CEILING)
        );
        let held = |data: Vec<u8>| -> HashMap<Address, Account> {
            [(
                RENT_SYSVAR,
                Account {
                    data: Arc::from(data),
                    owner: Address::default(),
                    lamports: 1,
                },
            )]
            .into()
        };
        assert_eq!(
            lamports_per_byte_or_ceiling(&held(sysvar(5_080, 1.0))),
            Some(5_080)
        );
        // A rate at the ceiling is the rate.
        assert_eq!(
            lamports_per_byte_or_ceiling(&held(sysvar(6_960, 1.0))),
            Some(6_960)
        );
        // A sysvar above the ceiling gives no rate, and the ceiling does
        // not stand in for it.
        for above in [6_961, 9_000, u64::MAX] {
            assert_eq!(
                lamports_per_byte_or_ceiling(&held(sysvar(above, 1.0))),
                None,
                "{above}"
            );
        }
        // A sysvar that does not read has no rate, and no ceiling stands in
        // for it.
        assert_eq!(
            lamports_per_byte_or_ceiling(&held(sysvar(5_080, 1.5))),
            None
        );
    }
}
