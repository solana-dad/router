//! **The two accounts a redemption is ruled by**, decoded without
//! panicking: the treasury's management and its breaker.

use dad_venue::Address;

/// The Anchor discriminator of `TreasuryManagementV0`.
pub const TREASURY_PREFIX: [u8; 8] = [68, 111, 120, 209, 16, 110, 215, 59];

/// The Anchor discriminator of `AccountWindowedCircuitBreakerV0`.
pub const BREAKER_PREFIX: [u8; 8] = [134, 11, 69, 100, 90, 132, 174, 187];

/// What a redemption reads of a treasury's management.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Treasury {
    /// The token it pays.
    pub mint: Address,
    /// The token it redeems.
    pub supply_mint: Address,
    /// The token account it pays from.
    pub holding: Address,
    /// The exponent of its curve; zero is the linear one.
    pub exponent: u128,
    /// The second from which it redeems nothing.
    pub freeze: i64,
}

impl Treasury {
    /// The length of every account of the kind.
    pub const LEN: usize = 228;
    pub const MINT_AT: usize = 8;
    pub const SUPPLY_MINT_AT: usize = 40;
    const HOLDING_AT: usize = 104;
    const CURVE_AT: usize = 136;
    const EXPONENT_AT: usize = 137;
    const FREEZE_AT: usize = 153;

    /// `None` for an account of another shape, or of a curve that is not
    /// the program's only one.
    pub fn decode(data: &[u8]) -> Option<Treasury> {
        if data.len() != Treasury::LEN
            || !data.starts_with(&TREASURY_PREFIX)
            || data[Treasury::CURVE_AT] != 0
        {
            return None;
        }
        let address = |at: usize| {
            let bytes = data[at..].first_chunk().copied();
            bytes.map(Address::new_from_array)
        };
        Some(Treasury {
            mint: address(Treasury::MINT_AT)?,
            supply_mint: address(Treasury::SUPPLY_MINT_AT)?,
            holding: address(Treasury::HOLDING_AT)?,
            exponent: u128::from_le_bytes(*data[Treasury::EXPONENT_AT..].first_chunk()?),
            freeze: i64::from_le_bytes(*data[Treasury::FREEZE_AT..].first_chunk()?),
        })
    }
}

/// **How much may leave a treasury in a window of time**, and what has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Breaker {
    /// The window, in seconds.
    window: u64,
    /// Whether the threshold is an amount; otherwise it is a share of what
    /// the treasury holds, of `u64::MAX`.
    absolute: bool,
    threshold: u64,
    /// What had left by the second `since`, each payment counted less the
    /// longer ago it was.
    left: u64,
    since: i64,
}

impl Breaker {
    /// The length of every account of the kind.
    pub const LEN: usize = 212;
    const WINDOW_AT: usize = 104;
    const KIND_AT: usize = 112;
    const THRESHOLD_AT: usize = 113;
    const LEFT_AT: usize = 121;
    const SINCE_AT: usize = 129;

    /// `None` for an account of another shape.
    pub fn decode(data: &[u8]) -> Option<Breaker> {
        if data.len() != Breaker::LEN
            || !data.starts_with(&BREAKER_PREFIX)
            || data[Breaker::KIND_AT] > 1
        {
            return None;
        }
        let word = |at: usize| data[at..].first_chunk().map(|b| u64::from_le_bytes(*b));
        Some(Breaker {
            window: word(Breaker::WINDOW_AT)?,
            absolute: data[Breaker::KIND_AT] == 1,
            threshold: word(Breaker::THRESHOLD_AT)?,
            left: word(Breaker::LEFT_AT)?,
            since: i64::from_le_bytes(*data[Breaker::SINCE_AT..].first_chunk()?),
        })
    }

    /// **Whether `amount` may leave a treasury that holds `held` at the
    /// second `now`**: with what is still counted of earlier payments it
    /// is not over the threshold.
    pub fn lets(&self, amount: u64, held: u64, now: i64) -> bool {
        let threshold = if self.absolute {
            self.threshold
        } else {
            let share = u128::from(held) * u128::from(self.threshold) / u128::from(u64::MAX);
            share as u64
        };
        self.counted(now)
            .and_then(|counted| counted.checked_add(amount))
            .is_some_and(|counted| counted <= threshold)
    }

    /// What is still counted at `now` of earlier payments; `None` where
    /// the program's count fails: no window, or a clock before the last.
    fn counted(&self, now: i64) -> Option<u64> {
        let elapsed = u64::try_from(now.checked_sub(self.since)?).ok()?;
        let rest = self.window - elapsed.min(self.window);
        let counted = u128::from(self.left) * u128::from(rest);
        Some(counted.checked_div(u128::from(self.window))? as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// Every field is where the program writes it; another shape, and a
    /// curve the program does not have, is nothing.
    #[test]
    fn a_treasury_is_read_where_it_is_written() {
        let mut d = vec![0u8; Treasury::LEN];
        assert_eq!(Treasury::decode(&d), None);
        d[..8].copy_from_slice(&TREASURY_PREFIX);
        d[8..40].fill(1);
        d[40..72].fill(2);
        d[72..104].fill(9);
        d[104..136].fill(3);
        d[137..153].copy_from_slice(&4u128.to_le_bytes());
        d[153..161].copy_from_slice(&5i64.to_le_bytes());
        let read = Treasury {
            mint: key(1),
            supply_mint: key(2),
            holding: key(3),
            exponent: 4,
            freeze: 5,
        };
        assert_eq!(Treasury::decode(&d), Some(read));
        assert_eq!(Treasury::decode(&d[..Treasury::LEN - 1]), None);
        d[Treasury::CURVE_AT] = 1;
        assert_eq!(Treasury::decode(&d), None);
    }

    fn breaker(kind: u8, threshold: u64) -> Breaker {
        let mut d = vec![0u8; Breaker::LEN];
        d[..8].copy_from_slice(&BREAKER_PREFIX);
        d[104..112].copy_from_slice(&100u64.to_le_bytes());
        d[112] = kind;
        d[113..121].copy_from_slice(&threshold.to_le_bytes());
        d[121..129].copy_from_slice(&50u64.to_le_bytes());
        d[129..137].copy_from_slice(&1_000i64.to_le_bytes());
        assert_eq!(Breaker::decode(&d[1..]), None);
        Breaker::decode(&d).unwrap()
    }

    /// What has left is counted less as the window goes by, and what
    /// leaves with it may reach the threshold.
    #[test]
    fn a_window_lets_out_up_to_its_threshold() {
        for (b, held) in [(breaker(1, 60), 0), (breaker(0, u64::MAX / 10 + 1), 600)] {
            for (now, most) in [(1_000, 10), (1_050, 35), (1_100, 60), (9_999, 60)] {
                assert!(b.lets(most, held, now), "{now}");
                assert!(!b.lets(most + 1, held, now), "{now}");
            }
            assert!(!b.lets(0, held, 999));
        }
        let none = Breaker {
            window: 0,
            ..breaker(1, 60)
        };
        assert!(!none.lets(0, 0, 1_000));
    }
}
