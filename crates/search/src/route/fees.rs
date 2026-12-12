//! **The fees of a route, as the guard reads them**: each step's venue fee
//! on the side its module charged it, and what a mint withholds of each
//! transfer a step makes, as a step of its own.
//!
//! A module states its fee in atoms of one mint
//! ([`Quoted::fee_amount`](dad_venue::Quoted::fee_amount),
//! `fee_mint`): the step's input, where the fee is a share of what went
//! in, or its output, where what came out is what was left. A fee in a
//! third mint is not measured, as the guard says.
//!
//! The amounts of a step are the trader's: what left the trader and what
//! arrived ([`dad_venue::quote`]). Where a mint withholds a part of every
//! transfer (a Token-2022 transfer fee), what went in is withheld once on
//! the way to the pool, and what the pool sent once on the way back: each
//! is a fee of the trade, and the guard reads it as a step before the
//! pool's, or after it, at the schedule of the clock's epoch. What a pool
//! sent is the least that delivers what arrived, so a withholding is read
//! at most an atom under what it was.

use dad_token::fee::TransferFeeConfig;
use dad_venue::{Address, Refusal};

use super::rank::Whole;
use crate::guard::{FeeSide, Step};
use crate::market::{Market, MintId};

/// **A list of at most `N` values of a type with no default**, held in
/// place: the guard's own steps and references.
#[derive(Debug, Clone, Copy)]
pub(super) struct Few<T: Copy, const N: usize> {
    len: usize,
    items: [T; N],
}

impl<T: Copy, const N: usize> Few<T, N> {
    /// An empty list, its places holding `fill`, which nothing reads.
    pub(super) const fn new(fill: T) -> Few<T, N> {
        Few {
            len: 0,
            items: [fill; N],
        }
    }

    /// Adds `value` at the end; a full list keeps what it has.
    pub(super) fn push(&mut self, value: T) {
        if let Some(place) = self.items.get_mut(self.len) {
            *place = value;
            self.len += 1;
        }
    }

    pub(super) fn clear(&mut self) {
        self.len = 0;
    }
}

impl<T: Copy, const N: usize> std::ops::Deref for Few<T, N> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.items[..self.len]
    }
}

/// The guard's steps of a route: three a step at most.
pub(super) type Steps = Few<Step, 12>;

/// A step that moved nothing, which an empty list's places hold.
pub(super) const NO_STEP: Step = Step {
    amount_in: 0,
    amount_out: 0,
    fee: 0,
    fee_side: FeeSide::Input,
};

/// A transfer fee the token program has no answer for.
const NO_ANSWER: Refusal =
    Refusal::Degenerate("a transfer fee the token program has no answer for");

/// **What a mint withholds of a transfer**, at the epoch; refused where
/// the mint does not read, which no route moves.
fn withholding<M: Market>(
    m: &M,
    mint: MintId,
    epoch: u64,
) -> Result<Option<TransferFeeConfig>, Refusal> {
    let mint = m.mint_info(mint).mint?;
    Ok(mint.transfer_fee.filter(|fee| fee.charges(Some(epoch))))
}

/// **The guard's steps of `route`**, at the clock's `epoch`, into `out`,
/// and whether no mint it moves withholds anything
/// ([`AtSpot::proportional`](crate::guard::AtSpot::proportional)).
/// Refused where a mint it moves does not read: such a route is not
/// served, and the mint's account is asked for where it is not held.
pub(super) fn steps<M: Market>(
    m: &M,
    epoch: u64,
    route: &Whole,
    out: &mut Steps,
) -> Result<bool, Refusal> {
    out.clear();
    let mut proportional = true;
    for said in route.hops.iter() {
        let hop = &said.hop;
        let into = withholding(m, hop.from, epoch)?;
        let back = withholding(m, hop.to, epoch)?;
        proportional &= into.is_none() && back.is_none();
        // Withheld on the way in: the pool took what was left.
        let mut taken = hop.amount_in;
        if let Some(fee) = into {
            let withheld = fee
                .fee_at(hop.amount_in, Some(epoch))
                .ok_or(NO_ANSWER)?
                .min(hop.amount_in);
            taken = hop.amount_in - withheld;
            out.push(Step {
                amount_in: hop.amount_in,
                amount_out: taken,
                fee: withheld,
                fee_side: FeeSide::Input,
            });
        }
        // Withheld on the way back: the pool sent the least that delivers
        // what arrived.
        let arrived = hop.priced.out;
        let sent = match back {
            Some(fee) => fee
                .pre_fee_amount_at(arrived, Some(epoch))
                .ok_or(NO_ANSWER)?
                .max(arrived),
            None => arrived,
        };
        let (fee, fee_side) = side(
            said.input,
            said.output,
            said.paid.fee_mint,
            said.paid.fee_amount,
        );
        out.push(Step {
            amount_in: taken,
            amount_out: sent,
            fee,
            fee_side,
        });
        if sent > arrived {
            out.push(Step {
                amount_in: sent,
                amount_out: arrived,
                fee: sent - arrived,
                fee_side: FeeSide::Output,
            });
        }
    }
    Ok(proportional)
}

/// **Whether no mint `route` moves withholds anything** at the epoch;
/// refused where one does not read.
pub(super) fn proportional<M: Market>(m: &M, epoch: u64, route: &Whole) -> Result<bool, Refusal> {
    let mut proportional = true;
    for mint in route.mints() {
        proportional &= withholding(m, mint, epoch)?.is_none();
    }
    Ok(proportional)
}

/// The side a venue's fee was taken on, and the fee the guard reads: a fee
/// in a third mint is not measured.
fn side(input: Address, output: Address, fee_mint: Address, fee: u64) -> (u64, FeeSide) {
    if fee_mint == input {
        (fee, FeeSide::Input)
    } else if fee_mint == output {
        (fee, FeeSide::Output)
    } else {
        (0, FeeSide::Input)
    }
}

#[cfg(test)]
mod tests {
    use dad_testkit::accounts::Mint;
    use dad_testkit::vaults::VaultsSpec;
    use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};

    use super::super::quote::kit::{self, ask, mint, Kit};
    use super::super::NoAnswer;
    use crate::guard::{Against, Declined, Limits};

    const E12: u64 = 1_000_000_000_000;

    /// A coin whose mint withholds `bps` of every transfer, and its pool
    /// against `hub` holding `held`.
    fn taxed(
        kit: &mut Kit,
        hub: dad_venue::Address,
        bps: u16,
        held: [u64; 2],
    ) -> dad_venue::Address {
        let coin = mint(&format!("taxed {bps}"));
        kit.chain
            .put(coin, Mint::spl(6).with_fee(bps, u64::MAX).account());
        let spec = VaultsSpec::new(mint(&format!("taxed pool {bps}")), coin, hub, held)
            .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
        kit.vaults(spec);
        coin
    }

    /// **What a mint withholds is a fee of the trade**: a coin whose mint
    /// keeps seventy percent of every transfer, through a pool that keeps
    /// thirty bps, is declined for its fee, sold (withheld on the way in)
    /// and bought (withheld on the way back), the step that keeps most the
    /// mint's.
    #[test]
    fn a_mint_that_withholds_seventy_percent_is_a_fee_both_ways() {
        let [s, ..] = kit::hubs();
        let mut kit = Kit::default();
        let coin = taxed(&mut kit, s, 7_000, [E12, E12]);
        let market = kit.market();
        for (input, output) in [(coin, s), (s, coin)] {
            match kit::quote(&market, &ask(input, output, 1_000_000_000, 1)) {
                Err(NoAnswer::Declined(Declined::Fee { bps, step_bps, .. }, _)) => {
                    assert!((7_000..=7_020).contains(&bps), "{bps}");
                    assert_eq!(step_bps, 7_000);
                }
                other => panic!("{input} to {output}: {other:?}"),
            }
        }
    }

    /// **A trade worth more than a u64 at its own spot price is measured
    /// backward**, from what its output costs, where no mint it moves
    /// withholds; across a mint that withholds, that way is not read and
    /// the trade is unmeasured.
    #[test]
    fn a_trade_past_a_u64_is_measured_backward_only_across_mints_that_withhold_nothing() {
        let [s, ..] = kit::hubs();
        let plain = mint("plain");
        let mut kit = Kit::default();
        kit.pool(plain, s, [1_000_000, 10_000_000_000_000_000_000], 30);
        let coin = taxed(&mut kit, s, 100, [1_000_000, 10_000_000_000_000_000_000]);
        let market = kit.market();
        let mut asked = ask(plain, s, 10_000_000, 1);
        asked.limits.impact_bps = 10_000;
        let answer = kit::quote(&market, &asked).unwrap();
        let impact = answer.measured.impact.expect("measured backward");
        assert_eq!(impact.against, Against::Own);
        assert!((9_000..9_200).contains(&impact.bps), "{impact:?}");
        let mut across = ask(coin, s, 10_000_000, 1);
        across.limits = Limits {
            impact_bps: 10_000,
            ..Limits::DEFAULT
        };
        assert!(matches!(
            kit::quote(&market, &across),
            Err(NoAnswer::Declined(Declined::ImpactUnknown, _))
        ));
    }
}
