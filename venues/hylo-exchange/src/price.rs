//! **What a swap pays**, as the program works it out, in the integers it
//! uses: billionths for a price, a ratio and an amount of what backs hyUSD;
//! millionths for hyUSD and the leveraged tokens.
//!
//! hyUSD is worth a dollar while what backs it is worth more than it. The
//! leveraged token is worth what is left. The program takes the price at the
//! edge of Pyth's range that costs the trader: the low one for what comes
//! in, the high one for what goes out.

use dad_num::rate::at_ratio;

use crate::accounts::Fee;

/// One, in billionths; a dollar's millionths; the parts of the two kinds of
/// fee.
pub const ONE: u64 = 1_000_000_000;
const MILLION: u64 = 1_000_000;
const THOUSAND: u64 = 1_000;
pub const FINE: u64 = 100_000;
pub const COARSE: u64 = 10_000;

/// The ratios that part the zones of a leveraged token's fees: under the
/// first none is minted nor redeemed.
const DEPEG: u64 = 1_000_000_000;
const LOW: u64 = 1_200_000_000;
const HEALTHY: u64 = 1_350_000_000;

/// The fee of minting hyUSD at each ratio, and of redeeming it: both in
/// hundred-thousandths, straight between two points.
const MINT_FEE: [(u64, u64); 21] = [
    (150_000, 800),
    (151_000, 780),
    (152_000, 750),
    (153_000, 740),
    (154_000, 720),
    (155_000, 710),
    (156_000, 700),
    (157_000, 690),
    (158_000, 680),
    (159_000, 670),
    (160_000, 660),
    (161_000, 650),
    (162_000, 650),
    (163_000, 640),
    (164_000, 630),
    (165_000, 630),
    (166_000, 620),
    (167_000, 610),
    (168_000, 610),
    (169_000, 605),
    (170_000, 605),
];
const REDEEM_FEE: [(u64, u64); 11] = [
    (130_000, 0),
    (132_000, 45),
    (134_000, 77),
    (135_000, 91),
    (137_000, 113),
    (138_000, 123),
    (140_000, 140),
    (141_000, 148),
    (143_000, 162),
    (145_000, 174),
    (150_000, 200),
];

/// `⌊a · b / c⌋`. `None` past a u64 or over nothing.
fn floor(a: u64, b: u64, c: u64) -> Option<u64> {
    let whole = (u128::from(a) * u128::from(b)).checked_div(u128::from(c))?;
    u64::try_from(whole).ok()
}

/// `⌈a · b / c⌉`, the same.
fn ceil(a: u64, b: u64, c: u64) -> Option<u64> {
    let whole = u128::from(a) * u128::from(b);
    (c != 0).then(|| whole.div_ceil(u128::from(c)).try_into().ok())?
}

/// A curve at `ratio`, in hundred-thousandths. `None` off its ends.
fn on(curve: &[(u64, u64)], ratio: u64) -> Option<u64> {
    let next = curve.partition_point(|(x, _)| *x < ratio).max(1);
    let ((x0, y0), (x1, y1)) = (curve[next - 1], *curve.get(next)?);
    let along = ratio.checked_sub(x0)?;
    // Rounded up, a fall towards nothing.
    match y1.checked_sub(y0) {
        Some(rise) => Some(y0 + ceil(rise, along, x1 - x0)?),
        None => Some(y0 - floor(y0 - y1, along, x1 - x0)?),
    }
}

/// The fee of minting at a ratio of billionths: none under 1.5.
fn mint_fee(ratio: u64) -> Option<u64> {
    let last = MINT_FEE[MINT_FEE.len() - 1].0;
    on(&MINT_FEE, (ratio / COARSE).min(last))
}

/// The fee of redeeming: none under 1.3, and no redemption over 1.5.
fn redeem_fee(ratio: u64) -> Option<u64> {
    on(&REDEEM_FEE, (ratio / COARSE).max(REDEEM_FEE[0].0))
}

/// **What backs hyUSD**, and what it owes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Books {
    /// What there is of it, in billionths, and its price either side.
    pub backs: u64,
    pub low: u64,
    pub high: u64,
    /// The hyUSD minted on it, and the leveraged tokens there are.
    pub stable: u64,
    pub lever: u64,
    /// The ratio under which no hyUSD is minted.
    pub threshold: u64,
    pub fees: [Fee; 3],
    /// The hyUSD that is never redeemed, and the most the leveraged token
    /// may be worth.
    pub floor: u64,
    pub cap: Option<u64>,
}

/// **The unit of a token that backs hyUSD.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unit {
    /// How many billionths an atom is.
    pub scale: u64,
    /// What one is worth in what the program counts, in billionths: a staked
    /// SOL in SOL, or one.
    pub worth: u64,
    /// The atoms the program holds of it.
    pub holds: u64,
}

impl Unit {
    /// `amount` in billionths, as the program counts it.
    fn counted(&self, amount: u64) -> Option<u64> {
        floor(amount, self.worth, ONE)
    }
}

/// **A swap of a pair**, by what goes in and what comes out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// What backs hyUSD in, hyUSD out, and back.
    MintStable,
    RedeemStable,
    /// The same for the leveraged token.
    MintLever,
    RedeemLever,
}

/// **What a swap pays**, and the fee it is charged, of the token the fee is
/// taken in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filled {
    pub out: u64,
    pub fee: u64,
    /// What it is worth in hyUSD, which the program counts against what an
    /// epoch mints or redeems.
    pub volume: u64,
}

/// `amount` less `rate` parts of `whole`, the fee rounded up.
fn less(amount: u64, rate: u64, whole: u64) -> Option<(u64, u64)> {
    let fee = ceil(amount, rate, whole)?;
    Some((amount.checked_sub(fee)?, fee))
}

impl Books {
    /// The ratio of `backs` to `stable`, in billionths: [`u64::MAX`] where
    /// there is no hyUSD.
    fn ratio_of(&self, backs: u64, stable: u64) -> Option<u64> {
        match stable {
            0 => Some(u64::MAX),
            _ => floor(backs, self.low, stable.checked_mul(THOUSAND)?),
        }
    }

    fn ratio(&self) -> Option<u64> {
        self.ratio_of(self.backs, self.stable)
    }

    /// Whether hyUSD is minted: the ratio is over the threshold.
    fn mints(&self) -> Option<bool> {
        Some(self.ratio()? >= self.threshold)
    }

    /// **Whether the program runs `way`** as the books are.
    pub fn runs(&self, way: Way) -> Option<bool> {
        let pegged = self.ratio()? >= DEPEG;
        Some(match way {
            Way::MintStable => self.mints()?,
            Way::RedeemStable => true,
            Way::MintLever | Way::RedeemLever => pegged,
        })
    }

    /// What hyUSD is worth, in billionths of a dollar.
    fn dollar(&self) -> Option<u64> {
        match self.ratio()? {
            ratio if ratio < DEPEG => Some(ratio),
            _ => Some(ONE),
        }
    }

    /// What the leveraged token is worth as it is minted: rounded up, at the
    /// high price.
    fn lever_minted(&self) -> Option<u64> {
        if self.lever == 0 {
            return Some(ONE);
        }
        let backs = ceil(self.backs, self.high, ONE)?;
        let owes = floor(self.stable, self.dollar()?, ONE)?.checked_mul(THOUSAND)?;
        ceil(backs.checked_sub(owes)?, MILLION, self.lever).filter(|worth| *worth != 0)
    }

    /// And as it is redeemed: rounded down, at the low price.
    fn lever_redeemed(&self) -> Option<u64> {
        if self.lever == 0 {
            return Some(ONE);
        }
        let backs = floor(self.backs, self.low, ONE)?;
        let owes = ceil(self.stable, self.dollar()?, ONE)?.checked_mul(THOUSAND)?;
        floor(backs.checked_sub(owes)?, MILLION, self.lever).filter(|worth| *worth != 0)
    }

    /// The fees of a leveraged token's swap that leaves `backs` to `stable`:
    /// of that ratio, or of the one before it where it is worse.
    fn zone(&self, backs: u64, stable: u64) -> Option<usize> {
        match self.ratio_of(backs, stable)?.min(self.ratio()?) {
            ratio if ratio < DEPEG => None,
            ratio if ratio < LOW => Some(2),
            ratio if ratio < HEALTHY => Some(1),
            _ => Some(0),
        }
    }

    /// The millionths of a token worth `worth` that `amount` pays for, in
    /// billionths.
    fn paid(&self, amount: u64, worth: u64) -> Option<u64> {
        Some(floor(amount, self.low, worth)? / THOUSAND)
    }

    /// What `amount` millionths of a token worth `worth` are redeemed for, in
    /// the billionths of `unit`.
    fn redeemed(&self, unit: &Unit, amount: u64, worth: u64) -> Option<u64> {
        let counted = floor(amount.checked_mul(THOUSAND)?, worth, self.high)?;
        floor(counted, ONE, unit.worth)
    }

    /// The most hyUSD there may be more of, as `target` hundredths of what
    /// backs it.
    fn mintable(&self) -> Option<u64> {
        let target = self.threshold / 10_000_000;
        let over = target.checked_sub(100).filter(|over| *over != 0)?;
        let backs = floor(self.backs, self.low, ONE)?;
        let taken = ceil(self.stable, target, 100)?.checked_mul(THOUSAND)?;
        Some(backs.checked_sub(taken)? / over / 10)
    }

    /// Whether the leveraged token stays under its cap with `out` more.
    fn under_cap(&self, out: u64) -> Option<bool> {
        let Some(cap) = self.cap else {
            return Some(true);
        };
        let supply = self.lever.checked_add(out)?.checked_mul(THOUSAND)?;
        Some(ceil(supply, self.lever_minted()?, ONE)? <= cap)
    }

    /// Whether `amount` of hyUSD leaves the least there is.
    fn burns(&self, amount: u64) -> bool {
        let left = self.stable.checked_sub(amount);
        left.is_some_and(|left| left >= self.floor)
    }

    /// **What the program pays for `amount`** of the input, and nothing where
    /// it refuses.
    pub fn filled(&self, way: Way, unit: &Unit, amount: u64) -> Option<Filled> {
        match way {
            Way::MintStable => {
                let given = amount.checked_mul(unit.scale)?;
                let counted = unit.counted(given)?;
                let dollar = self.dollar()?;
                let more = self.paid(counted, dollar)?;
                let after = self.ratio_of(
                    self.backs.checked_add(counted)?,
                    self.stable.checked_add(more)?,
                )?;
                let (left, fee) = less(given, mint_fee(after)?, FINE)?;
                let out = self.paid(unit.counted(left)?, dollar)?;
                (out <= self.mintable()?).then_some(Filled {
                    out,
                    fee,
                    volume: out,
                })
            }
            Way::RedeemStable => {
                let dollar = self.dollar()?;
                let gross = self.redeemed(unit, amount, dollar)?;
                let counted = unit.counted(gross)?;
                let after = self.ratio_of(
                    self.backs.checked_sub(counted)?,
                    self.stable.checked_sub(self.paid(counted, dollar)?)?,
                )?;
                let (left, fee) = less(gross, redeem_fee(after)?, FINE)?;
                let held = gross <= unit.holds.checked_mul(unit.scale)?;
                (held && self.burns(amount)).then_some(Filled {
                    out: left / unit.scale,
                    fee,
                    volume: self.paid(unit.counted(left)?, ONE)?,
                })
            }
            Way::MintLever => {
                let given = amount.checked_mul(unit.scale)?;
                let backs = self.backs.checked_add(unit.counted(given)?)?;
                let rate = self.fees[self.zone(backs, self.stable)?].mint;
                let (left, fee) = less(given, rate, COARSE)?;
                let left = unit.counted(left)?;
                let out = self.paid(left, self.lever_minted()?)?;
                self.under_cap(out)?.then_some(Filled {
                    out,
                    fee,
                    volume: self.paid(left, ONE)?,
                })
            }
            Way::RedeemLever => {
                let worth = self.lever_redeemed()?;
                let gross = self.redeemed(unit, amount, worth)?;
                let backs = self.backs.checked_sub(unit.counted(gross)?)?;
                let rate = self.fees[self.zone(backs, self.stable)?].redeem;
                let (left, fee) = less(gross, rate, COARSE)?;
                let held = gross <= unit.holds.checked_mul(unit.scale)?;
                (held && amount <= self.lever).then_some(Filled {
                    out: left / unit.scale,
                    fee,
                    volume: self.paid(unit.counted(left)?, ONE)?,
                })
            }
        }
    }

    /// **The rate of `way` before a swap moves it**, its fee taken.
    pub fn rate(&self, way: Way, unit: &Unit) -> Option<Rate> {
        let ratio = self.ratio()?;
        let zone = self.zone(self.backs, self.stable);
        // The fee grows with a swap that lowers the ratio: the lowest one it
        // can meet, whatever the zone it ends in.
        let redeem = || {
            let worse = self.fees.get(zone?..)?;
            worse.iter().map(|fee| fee.redeem).min()
        };
        let unit_in = u128::from(unit.scale) * u128::from(unit.worth);
        let thousand = u128::from(THOUSAND);
        let (one, low, high) = (u128::from(ONE), u128::from(self.low), u128::from(self.high));
        let (fee, whole, gives, takes) = match way {
            // The program rounds the hyUSD down as it works out the ratio
            // after the swap: that ratio can read an atom better.
            Way::MintStable => {
                let fee = mint_fee(ratio)?.min(mint_fee(ratio.saturating_add(1))?);
                (
                    fee,
                    FINE,
                    unit_in * low,
                    one * thousand * u128::from(self.dollar()?),
                )
            }
            Way::RedeemStable => {
                let fee = redeem_fee(ratio.saturating_sub(1))?;
                let gives = thousand * one * u128::from(self.dollar()?);
                (fee, FINE, gives, unit_in * high)
            }
            Way::MintLever => {
                let takes = one * thousand * u128::from(self.lever_minted()?);
                (self.fees[zone?].mint, COARSE, unit_in * low, takes)
            }
            Way::RedeemLever => {
                let gives = thousand * one * u128::from(self.lever_redeemed()?);
                (redeem()?, COARSE, gives, unit_in * high)
            }
        };
        Rate::new(gives, takes, fee, whole)
    }
}

/// **A rate and its fee**: `gives` atoms out for `takes` in, of which `kept`
/// parts of `whole` are left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    gives: u128,
    takes: u128,
    kept: u64,
    whole: u64,
}

impl Rate {
    /// `None` for a rate of nothing, and a fee that leaves nothing.
    pub fn new(gives: u128, takes: u128, fee: u64, whole: u64) -> Option<Rate> {
        let kept = whole.checked_sub(fee).filter(|kept| *kept != 0)?;
        (gives != 0 && takes != 0).then_some(Rate {
            gives,
            takes,
            kept,
            whole,
        })
    }

    /// **What `amount` is worth at the rate**: of the input, what it pays,
    /// rounded up; of the output (`given` false), what it costs, rounded
    /// down. [`u64::MAX`] is that much at least.
    pub fn at_spot(&self, amount: u64, given: bool) -> Option<u64> {
        let of = |part: u64| u128::from(amount) * u128::from(part);
        match given {
            true => at_ratio(
                of(self.kept),
                self.gives,
                self.takes,
                self.whole.into(),
                true,
            ),
            false => at_ratio(
                of(self.whole),
                self.takes,
                self.gives,
                self.kept.into(),
                false,
            ),
        }
    }
}

/// **What `amount` less a fee of ten-thousandths pays**, one for one: USDC
/// and hyUSD, one for the other.
pub fn straight(amount: u64, fee: u64) -> Option<Filled> {
    let (out, fee) = less(amount, fee, COARSE)?;
    Some(Filled {
        out,
        fee,
        volume: 0,
    })
}
