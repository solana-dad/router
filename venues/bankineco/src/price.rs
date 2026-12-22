//! **What a swap pays**: the vault's price of a share, the asset's price in
//! the program's dollars, and the vault's fee, each rounded as the program
//! rounds it.
//!
//! ```text
//! deposit:   value  = floor(asset * price)
//!            minted = floor(value * shares / worth)
//!            paid   = minted - floor(minted * fee)
//! withdraw:  value  = floor(shares in * worth / shares)
//!            net    = value - floor(value * fee)
//!            paid   = floor(net / price)
//! ```
//!
//! `worth` is the vault's value less its tranches'. The two prices are the
//! vault's own numbers: no swap moves them but by its roundings and fees.

use dad_num::rate::at_ratio;

/// Basis points in the whole.
pub const WHOLE: u64 = 10_000;
/// A price of one dollar.
pub const ONE: u64 = 1_000_000;

/// Which way a swap goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The asset in, shares out.
    Deposit,
    /// Shares in, the asset out.
    Withdraw,
}

/// **What the vault prices a swap at**, one way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    way: Way,
    /// The asset's price, in millionths; not zero.
    price: u64,
    /// The shares there are, and what they are worth. One for one where
    /// there is none yet.
    shares: u64,
    worth: u64,
    /// At most the whole.
    fee_bps: u64,
}

/// What a swap leaves as a fee and what it pays, both of the output, and
/// the value it brings to the vault or, the fee taken, lets out of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filled {
    pub fee: u64,
    pub out: u64,
    pub value: u64,
}

fn part(amount: u64, of: u64, whole: u64) -> Option<u64> {
    u64::try_from(u128::from(amount) * u128::from(of) / u128::from(whole)).ok()
}

impl Rate {
    /// `None` where the program swaps at none: no price, a fee over the
    /// whole, shares that are worth nothing, a withdrawal where there is
    /// no share.
    pub fn new(way: Way, price: u64, shares: u64, worth: u64, fee_bps: u16) -> Option<Rate> {
        let (shares, worth) = match (way, shares) {
            (Way::Deposit, 0) => (1, 1),
            _ => (shares, worth),
        };
        let fee_bps = u64::from(fee_bps);
        (price != 0 && shares != 0 && worth != 0 && fee_bps <= WHOLE).then_some(Rate {
            way,
            price,
            shares,
            worth,
            fee_bps,
        })
    }

    /// **A swap of `amount`**, as the program works it out. `None` where a
    /// number is past a `u64`, where it pays nothing, or where a
    /// withdrawal's fee is some value and no whole share, which the
    /// program refuses.
    pub fn filled(&self, amount: u64) -> Option<Filled> {
        let filled = match self.way {
            Way::Deposit => {
                let value = part(amount, self.price, ONE)?;
                let minted = part(value, self.shares, self.worth)?;
                let fee = part(minted, self.fee_bps, WHOLE)?;
                Filled {
                    fee,
                    out: minted - fee,
                    value,
                }
            }
            Way::Withdraw => {
                let value = part(amount, self.worth, self.shares)?;
                let fee = part(value, self.fee_bps, WHOLE)?;
                if fee != 0 && part(amount, self.fee_bps, WHOLE)? == 0 {
                    return None;
                }
                let out = part(value - fee, ONE, self.price)?;
                Filled {
                    fee: part(value, ONE, self.price)? - out,
                    out,
                    value: value - fee,
                }
            }
        };
        (filled.out != 0).then_some(filled)
    }

    /// **What `amount` is worth at the vault's rate**, its two prices and
    /// its fee with no rounding between them: of the input, what it pays,
    /// rounded up; of the output (`exact_in` false), what it costs, rounded
    /// down. [`u64::MAX`] is that much at least. `None` where the fee is
    /// the whole.
    pub fn at_spot(&self, amount: u64, exact_in: bool) -> Option<u64> {
        let kept = u128::from(WHOLE - self.fee_bps);
        let (shares, worth) = (u128::from(self.shares), u128::from(self.worth));
        let (price, one, whole) = (u128::from(self.price), u128::from(ONE), u128::from(WHOLE));
        // The output's side of the rate over the input's, each a u64 and
        // a product under 2^78.
        let (gives, takes) = match self.way {
            Way::Deposit => ((shares, price * kept), (worth, one * whole)),
            Way::Withdraw => ((worth, one * kept), (shares, price * whole)),
        };
        let amount = u128::from(amount);
        if kept == 0 {
            None
        } else if exact_in {
            at_ratio(amount * gives.0, gives.1, takes.0, takes.1, true)
        } else {
            at_ratio(amount * takes.0, takes.1, gives.0, gives.1, false)
        }
    }

    /// **The small-trade bound**: the most a swap is paid over
    /// [`Rate::at_spot`]. A withdrawal's fee is rounded down in value, and
    /// under a dollar the part of an atom it leaves is worth an atom of the
    /// asset or more. A deposit's is rounded down in shares: the answer,
    /// rounded up, covers it.
    pub fn beats_spot_by(&self) -> u64 {
        match self.way {
            Way::Withdraw if self.fee_bps != 0 => (WHOLE - 1) * ONE / WHOLE / self.price,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAYS: [Way; 2] = [Way::Deposit, Way::Withdraw];

    /// The amounts the program paid when it ran them, on two vaults of
    /// mainnet's: one of no tranche, one of two whose asset is under a
    /// dollar.
    #[test]
    fn a_swap_pays_what_the_program_paid() {
        let plain =
            |way, fee| Rate::new(way, ONE, 4_566_459_145_329, 4_668_295_750_728, fee).unwrap();
        let tranched = |way, fee| {
            let worth = 9_573_252_424_979 - 1_310_423_807_514 - 140_467_429_893;
            Rate::new(way, 999_779, 7_237_000_398_139, worth, fee).unwrap()
        };
        let billion = 1_000_000_000;
        for (rate, amount, out) in [
            (plain(Way::Deposit, 0), billion, 978_185_485),
            (plain(Way::Deposit, 1), billion, 978_087_667),
            (plain(Way::Deposit, 9_999), billion, 97_819),
            (plain(Way::Withdraw, 5), billion, 1_021_789_849),
            (plain(Way::Withdraw, 5), 1_000, 1_022),
            (tranched(Way::Deposit, 0), billion, 890_800_206),
            (tranched(Way::Withdraw, 5), billion, 1_122_024_885),
            (tranched(Way::Withdraw, 5), 10_000_000, 11_220_248),
        ] {
            assert_eq!(rate.filled(amount).unwrap().out, out, "{rate:?} {amount}");
        }
        // An atom that mints nothing; a fee that is no whole share.
        assert_eq!(plain(Way::Deposit, 0).filled(1), None);
        assert_eq!(plain(Way::Deposit, 10_000).filled(billion), None);
        assert_eq!(plain(Way::Withdraw, 5).filled(1_999), None);
        assert!(plain(Way::Withdraw, 5).filled(2_000).is_some());
    }

    /// What the program swaps at none of; the first share is one dollar.
    #[test]
    fn a_vault_with_no_price_has_no_rate() {
        for way in WAYS {
            assert_eq!(Rate::new(way, 0, 1, 1, 0), None);
            assert_eq!(Rate::new(way, ONE, 1, 0, 0), None);
            assert_eq!(Rate::new(way, ONE, 1, 1, 10_001), None);
        }
        assert_eq!(Rate::new(Way::Withdraw, ONE, 0, 0, 0), None);
        let first = Rate::new(Way::Deposit, ONE, 0, 0, 0).unwrap();
        assert_eq!(first.filled(7).unwrap().out, 7);
    }

    /// No swap is paid more over the spot answer than the bound, at any
    /// price, share, fee and amount, and swaps come to it; an answer costs
    /// its amount or more.
    #[test]
    fn a_swap_beats_the_spot_answer_by_the_bound_at_most() {
        let amounts = [
            1,
            2,
            3,
            7,
            40,
            999,
            2_000,
            2_001,
            12_345,
            9_999_999,
            1 << 40,
        ];
        let (mut swaps, mut most) = (0, 0);
        for way in WAYS {
            for price in [400_000, 999_779, ONE, 1_000_001, 1_084_883, 3_000_000] {
                for (shares, worth) in [(1_000, 1_000), (977, 1_000_003), (1_000_003, 977)] {
                    for fee in [0, 5, 306, 9_999] {
                        let rate = Rate::new(way, price, shares, worth, fee).unwrap();
                        for amount in amounts {
                            let spot = rate.at_spot(amount, true).unwrap();
                            assert!(rate.at_spot(spot, false).unwrap() >= amount);
                            let Some(Filled { out, .. }) = rate.filled(amount) else {
                                continue;
                            };
                            swaps += 1;
                            let over = out.saturating_sub(spot);
                            assert!(over <= rate.beats_spot_by(), "{rate:?} {amount} {over}");
                            most = most.max(over);
                        }
                    }
                }
            }
        }
        assert!(swaps > 800, "{swaps}");
        assert_eq!(most, 2);
        let whole = Rate::new(Way::Deposit, ONE, 1, 1, 10_000).unwrap();
        assert_eq!(whole.at_spot(1, true), None);
        assert_eq!(whole.at_spot(1, false), None);
    }
}
