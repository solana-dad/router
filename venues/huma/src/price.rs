//! **What a mode's token is worth**, and what a withdrawal pays to be paid
//! at once, every step rounded as the program rounds it.
//!
//! ```text
//! assets     = counted assets * (1 + a year's interest / a year) ^ seconds
//! deposited  = USDC   * supply / assets
//! withdrawn  = tokens * assets / supply, less the fee
//! ```
//!
//! The fee rises by steps as what is liquid falls as a share of the pool:
//! a withdrawal pays each step on the part of it that lowers the share
//! through that step.

use dad_num::rate::at_ratio;

use crate::accounts::FeeStep;

const WHOLE: u128 = 10_000;
const YEAR: f64 = 31_536_000.0;

/// `base` to the power `n` as the program's own compiler takes it: by
/// squares, each rounded.
fn power(mut base: f64, mut n: u32) -> f64 {
    let mut power = 1.0;
    loop {
        if n & 1 == 1 {
            power *= base;
        }
        n /= 2;
        if n == 0 {
            return power;
        }
        base *= base;
    }
}

/// **What `assets` have grown to after `seconds`** at `a_year_bps`; `None`
/// past what the program's power takes.
pub fn grown(assets: u128, a_year_bps: f64, seconds: u64) -> Option<u128> {
    let seconds = i32::try_from(seconds).ok()?.unsigned_abs();
    if seconds == 0 || a_year_bps == 0.0 {
        return Some(assets);
    }
    let growth = power(1.0 + a_year_bps / 10_000.0 / YEAR, seconds);
    Some((assets as f64 * growth) as u128)
}

/// **What a mode holds and the tokens it is held for**, at a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    pub assets: u128,
    pub supply: u64,
}

impl Rate {
    /// The tokens a deposit of `amount` is given.
    pub fn tokens(&self, amount: u64) -> Option<u64> {
        let tokens = u128::from(amount) * u128::from(self.supply);
        u64::try_from(tokens.checked_div(self.assets)?).ok()
    }

    /// The USDC that `tokens` are, before the fee.
    pub fn worth(&self, tokens: u64) -> Option<u64> {
        let worth = u128::from(tokens).checked_mul(self.assets)?;
        u64::try_from(worth.checked_div(self.supply.into())?).ok()
    }

    /// **`amount` at the rate**, less `fee_bps` of the USDC withdrawn: of
    /// the input, what it pays, rounded up; of the output (`exact_in`
    /// false), what it costs, rounded down.
    pub fn at_spot(&self, deposit: bool, amount: u64, exact_in: bool, fee_bps: u16) -> Option<u64> {
        let (amount, supply) = (u128::from(amount), u128::from(self.supply));
        if deposit {
            let (to, from) = if exact_in {
                (supply, self.assets)
            } else {
                (self.assets, supply)
            };
            return at_ratio(amount, to, from, 1, exact_in);
        }
        let kept = WHOLE.checked_sub(fee_bps.into())?;
        if exact_in {
            at_ratio(amount * kept, self.assets, supply, WHOLE, true)
        } else {
            at_ratio(amount * WHOLE, supply, self.assets, kept, false)
        }
    }
}

/// The step a withdrawal starts in: the first whose share is over what is
/// liquid.
fn first(steps: &[FeeStep], liquid: u128, total: u128) -> Option<usize> {
    let share = liquid.checked_mul(WHOLE)?;
    steps
        .iter()
        .position(|step| share < total.saturating_mul(step.under_bps.into()))
}

/// **The fee's basis points on the next atom withdrawn.**
pub fn next_fee(steps: &[FeeStep], liquid: u128, total: u128) -> Option<u16> {
    first(steps, liquid, total).map(|at| steps[at].fee_bps)
}

/// **The fee on `amount` withdrawn** from a pool of `total`, `liquid` of
/// it. `None` where a part of it falls in a step that takes all, or in
/// none: the program lets nobody withdraw there.
pub fn fee(steps: &[FeeStep], amount: u64, mut liquid: u128, mut total: u128) -> Option<u64> {
    let mut left = u128::from(amount);
    let mut fee = 0;
    let mut at = first(steps, liquid, total)?;
    while left > 0 {
        // What takes the share down to the step under this one.
        let part = match at.checked_sub(1) {
            Some(below) => {
                let under = u128::from(steps[below].under_bps);
                let over = (liquid * WHOLE).saturating_sub(total.saturating_mul(under));
                left.min(over / (WHOLE - under))
            }
            None => left,
        };
        let bps = u128::from(steps[at].fee_bps);
        if part > 0 && bps == WHOLE {
            return None;
        }
        fee += (part * bps).div_ceil(WHOLE);
        left -= part;
        liquid = liquid.checked_sub(part)?;
        total = total.checked_sub(part)?;
        at = at.saturating_sub(1);
    }
    u64::try_from(fee).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PST: u128 = 433_739_013_821_919;
    const A_YEAR_BPS: f64 = 769.6103888577;

    /// What the program wrote as the mode's assets after these seconds.
    #[test]
    fn the_interest_is_the_programs() {
        for (seconds, interest) in [
            (1, 1_058_504),
            (2, 2_117_009),
            (59, 62_451_783),
            (3_600, 3_810_633_728),
            (86_401, 91_465_508_869),
            (1_000_000, 1_059_797_367_817),
            (31_536_000, 34_699_119_745_873),
            (63_072_000, 72_174_168_962_626),
        ] {
            let assets = grown(PST, A_YEAR_BPS, seconds);
            assert_eq!(assets, Some(PST + interest), "{seconds}");
        }
        // Nothing passes through a float where nothing is earned.
        let odd = (1 << 60) + 1;
        assert_eq!(grown(odd, 0.0, 99), Some(odd));
        assert_eq!(grown(odd, A_YEAR_BPS, 0), Some(odd));
        assert_eq!(grown(odd, A_YEAR_BPS, 1 << 31), None);
    }

    const STEPS: [FeeStep; 6] = {
        const fn step(under_bps: u16, fee_bps: u16) -> FeeStep {
            FeeStep { under_bps, fee_bps }
        }
        [
            step(500, 10_000),
            step(600, 180),
            step(800, 150),
            step(1_000, 100),
            step(1_200, 20),
            step(10_000, 3),
        ]
    };

    /// What the program took of these withdrawals: through several steps,
    /// within one, and of one that ends where it lets nobody withdraw.
    #[test]
    fn the_fee_is_the_programs() {
        for (amount, liquid, total, taken) in [
            (26_853_378, 42_054_701, 321_002_000, 226_310),
            (69_975, 104_024, 747_422, 545),
            (74_354, 116_192, 902_811, 658),
            (5_484_901, 28_099_525, 247_718_000, 25_270),
            (13_672_514, 77_890_012, 733_712_849, 96_560),
            (
                1_328_821_295_206,
                41_363_262_117_654,
                408_641_798_272_788,
                8_851_925_928,
            ),
            (
                4_228_384_981_947,
                40_159_189_128_927,
                384_349_366_127_887,
                26_957_160_789,
            ),
            (
                2_114_021_407_526,
                56_806_680_042_613,
                471_445_832_249_753,
                3_777_581_119,
            ),
        ] {
            assert_eq!(fee(&STEPS, amount, liquid, total), Some(taken), "{amount}");
        }
        assert_eq!(fee(&STEPS, 17_787, 25_293, 269_460), None);
        assert_eq!(next_fee(&STEPS, 1_199, 10_000), Some(20));
        assert_eq!(next_fee(&STEPS, 1_200, 10_000), Some(3));
        assert_eq!(next_fee(&STEPS, 10_000, 10_000), None);
    }

    /// The spot answer is the rate rounded once, outward: a swap is paid
    /// no more, and an atom withdrawn before another costs no more.
    #[test]
    fn no_swap_beats_the_spot_answer() {
        let rate = Rate {
            assets: PST,
            supply: 375_290_969_502_512,
        };
        for amount in [3, 1_000, 999_999, 123_456_789_012] {
            let paid = rate.tokens(amount).unwrap();
            let spot = rate.at_spot(true, amount, true, 20).unwrap();
            assert!(spot - paid <= 1, "{amount}");
            assert!(rate.at_spot(true, paid, false, 20).unwrap() <= amount);
            let worth = rate.worth(amount).unwrap();
            let paid = worth - (worth * 20).div_ceil(10_000);
            let spot = rate.at_spot(false, amount, true, 20).unwrap();
            assert!((0..=2).contains(&(spot - paid)), "{amount}");
            assert!(rate.at_spot(false, paid, false, 20).unwrap() <= amount);
        }
        assert_eq!(rate.at_spot(false, 1, true, 10_001), None);
    }
}
