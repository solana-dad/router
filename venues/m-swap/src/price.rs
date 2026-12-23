//! **What a swap pays**, as the programs work it out. A swap is of an amount
//! of dollars: that much of the input is burnt and that much of the output
//! minted, each at what its own atom is worth, both rounded down.

use dad_num::rate::at_ratio;

use crate::accounts::Index;

/// One, in the trillionths an index is in.
pub const ONE: u64 = 1_000_000_000_000;
/// The most the programs take M's index for.
const MOST: u64 = 100 * ONE;

/// Why there is no index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoIndex {
    /// The dollar's program refuses the numbers.
    Refused,
    /// Its issuer keeps a part of what M earned since: the program works it
    /// out in floating point, which the module does not follow.
    Shared,
}

fn part(a: u64, b: u64, c: u64) -> Option<u64> {
    let part = (u128::from(a) * u128::from(b)).checked_div(u128::from(c))?;
    u64::try_from(part).ok()
}

/// **What an atom is worth in the swap**: the program counts what M earned
/// since it last did, before it burns or mints.
pub fn counted(last: &Index, of_m: u64) -> Result<u64, NoIndex> {
    if of_m == last.of_m {
        // Under one it is no index the program can have written.
        return Some(last.own)
            .filter(|own| *own >= ONE)
            .ok_or(NoIndex::Refused);
    }
    let sound = ONE <= last.own && last.own <= last.of_m && last.of_m < of_m && of_m <= MOST;
    if !sound || last.fee > 10_000 {
        return Err(NoIndex::Refused);
    }
    if last.fee != 0 {
        return Err(NoIndex::Shared);
    }
    part(of_m, ONE, last.of_m)
        .and_then(|grown| part(last.own, grown, ONE))
        .ok_or(NoIndex::Refused)
}

/// **What an atom of each is worth**, in trillionths of a dollar: one or
/// more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    pub input: u64,
    pub output: u64,
    pub m: u64,
}

/// **A swap**: the dollars it is of, and the atoms burnt, minted, and of M
/// moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swapped {
    pub dollars: u64,
    pub input: u64,
    pub output: u64,
    pub m: u64,
}

impl Rate {
    /// The swap of `dollars`. `None` where a side of it is nothing, which
    /// the programs refuse.
    fn swap(&self, dollars: u64) -> Option<Swapped> {
        let atoms = |index| part(dollars, ONE, index).filter(|atoms| *atoms != 0);
        Some(Swapped {
            dollars,
            input: atoms(self.input)?,
            output: atoms(self.output)?,
            m: atoms(self.m)?,
        })
    }

    /// **The swap that burns `input`**: the one of the most dollars, where
    /// several do.
    pub fn exact_in(&self, input: u64) -> Option<Swapped> {
        let next = u128::from(input) + 1;
        let most = (next * u128::from(self.input) - 1) / u128::from(ONE);
        self.swap(u64::try_from(most).ok()?)
            .filter(|swapped| swapped.input == input)
    }

    /// **The swap that mints `output`**: the one of the fewest dollars.
    pub fn exact_out(&self, output: u64) -> Option<Swapped> {
        let least = (u128::from(output) * u128::from(self.output)).div_ceil(u128::from(ONE));
        self.swap(u64::try_from(least).ok()?)
            .filter(|swapped| swapped.output == output)
    }

    /// What `amount` is worth of the other side: of the output where it is
    /// what goes in (`given`), rounded up; else of the input, rounded down.
    pub fn at_spot(&self, amount: u64, given: bool) -> Option<u64> {
        let (from, to) = match given {
            true => (self.input, self.output),
            false => (self.output, self.input),
        };
        at_ratio(amount.into(), from.into(), to.into(), 1, given)
    }

    /// **The most a swap of a given input is paid over that**: an atom burnt
    /// stands for every dollar short of the next one's.
    pub fn beats_spot_by(&self) -> u64 {
        (self.input.saturating_sub(1))
            .checked_div(self.output)
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EARNED: u64 = 1_052_538_674_622;
    const OF_M: u64 = 1_104_551_208_810;

    /// Every swap burns and mints what it was asked for, no other of as much
    /// pays more or costs less, and the bound is met and never passed.
    #[test]
    fn a_swap_is_the_best_of_those_that_do_what_is_asked() {
        for (input, output, bound) in [(ONE, ONE, 0), (EARNED, ONE, 1), (ONE, EARNED, 0)] {
            let rate = Rate {
                input,
                output,
                m: OF_M,
            };
            assert_eq!(rate.beats_spot_by(), bound);
            let mut beat = 0;
            for amount in 3..3_000 {
                let sold = rate.exact_in(amount).unwrap();
                assert_eq!(sold.input, amount);
                let more = rate.swap(sold.dollars + 1).unwrap();
                assert!(more.input > amount);
                let worth = rate.at_spot(amount, true).unwrap();
                assert!(sold.output <= worth + bound);
                beat = beat.max(sold.output.saturating_sub(worth));

                let bought = rate.exact_out(amount).unwrap();
                assert_eq!(bought.output, amount);
                assert!(rate.swap(bought.dollars - 1).unwrap().output < amount);
                assert!(bought.input >= rate.at_spot(amount, false).unwrap());
            }
            assert_eq!(beat, bound);
            assert_eq!(rate.exact_in(u64::MAX).is_some(), input == ONE);
        }
    }

    /// An atom of a dollar moves less than one of M, which the programs
    /// refuse.
    #[test]
    fn a_swap_of_no_m_is_none() {
        let rate = Rate {
            input: ONE,
            output: ONE,
            m: OF_M,
        };
        assert_eq!((rate.exact_in(1), rate.exact_out(1)), (None, None));
        assert!(rate.exact_in(2).is_some());
        assert_eq!((rate.exact_in(0), rate.exact_out(0)), (None, None));
    }

    #[test]
    fn an_index_grows_as_m_earned() {
        let last = Index {
            fee: 0,
            of_m: 1_100_000_000_000,
            own: 1_050_000_000_000,
        };
        assert_eq!(counted(&last, last.of_m), Ok(last.own));
        assert_eq!(counted(&last, 1_111_000_000_000), Ok(1_060_500_000_000));
        assert_eq!(counted(&last, last.of_m - 1), Err(NoIndex::Refused));
        assert_eq!(counted(&last, MOST + 1), Err(NoIndex::Refused));
        let of = |fee, own| counted(&Index { fee, own, ..last }, MOST);
        assert_eq!(of(1, last.own), Err(NoIndex::Shared));
        assert_eq!(of(10_001, last.own), Err(NoIndex::Refused));
        assert_eq!(of(0, ONE - 1), Err(NoIndex::Refused));
        assert_eq!(of(0, last.of_m + 1), Err(NoIndex::Refused));
        let under = Index {
            own: ONE - 1,
            ..last
        };
        assert_eq!(counted(&under, last.of_m), Err(NoIndex::Refused));
    }
}
