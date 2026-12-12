//! **The integrator's fee**, and the amounts of a route with it.
//!
//! The `swap` program takes the fee (its specification, section 8):
//!
//! - exact-in, on the input: `⌊deposit · bps / 10⁴⌋` leaves the deposit
//!   before the first step, which swaps the rest;
//! - exact-in, on the output: `⌊out · bps / 10⁴⌋` of what the last step
//!   delivered, and the wallet receives the rest;
//! - exact-out: always on the input, on the seed the header carries, and
//!   the first step starts from the rest. A fee on the output would
//!   deliver less than the exact amount asked.
//!
//! A step sent alone ([`crate::Form::Direct`]) has no program to take a
//! fee, and is not built with one.

use dad_venue::{max_in, Address, Decline, Mode};
use dad_wire::consts::MAX_FEE_BPS_CAP;

use crate::{Declined, Fact, Request, WalletFacts};
use dad_token::pda::Atas;

const BPS: u128 = 10_000;

/// **A fee, as the route is built with it**: more than nothing, and at
/// most what the program ever takes ([`MAX_FEE_BPS_CAP`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Charge {
    pub wallet: Address,
    pub bps: u16,
    pub on_input: bool,
    /// The input the quote served with the fee in it.
    pub priced: Option<u64>,
}

impl Charge {
    /// The fee a request asks for, or none: a fee of 0 basis points is no
    /// fee. One past the program's ceiling is taken at the ceiling, as a
    /// build has always taken it; the deploy's own ceiling, which can be
    /// lower, is the encoder's to hold ([`crate::swap_ix`]).
    ///
    /// An exact-out takes its fee on the input, and is declined with the
    /// fee on the output (`exact_out_shape`, the word a client has always
    /// read for it).
    pub fn of(req: &Request<'_>) -> Result<Option<Charge>, Declined> {
        let Some(fee) = req.fee.filter(|fee| fee.bps > 0) else {
            return Ok(None);
        };
        if req.mode == Mode::ExactOut && !fee.on_input {
            return Err(Declined::Leg {
                route: 0,
                step: 0,
                why: Decline::ExactOutShape("an exact-out takes its fee on the input"),
            });
        }
        Ok(Some(Charge {
            wallet: fee.wallet,
            bps: fee.bps.min(MAX_FEE_BPS_CAP),
            on_input: fee.on_input,
            priced: fee.priced,
        }))
    }

    /// The fee on `gross`: `⌊gross · bps / 10⁴⌋`, the program's rounding.
    pub fn on(&self, gross: u64) -> u64 {
        // Never above `gross`: it fits.
        (u128::from(gross) * u128::from(self.bps) / BPS) as u64
    }

    /// **The least deposit that leaves `first` to the first step** once the
    /// fee is taken from it: the smallest `G` with `G − ⌊G·bps/10⁴⌋ ≥
    /// first`. That function of `G` grows by 0 or 1 an atom, so the least
    /// such `G` leaves exactly `first`.
    pub fn gross_in(&self, first: u64) -> u64 {
        if first == 0 {
            return 0;
        }
        // G − ⌊G·b/10⁴⌋ = ⌈G·(10⁴ − b)/10⁴⌉ ≥ I  ⇔  G > (I − 1)·10⁴/(10⁴ − b).
        let keep = BPS - u128::from(self.bps);
        let gross = (u128::from(first) - 1) * BPS / keep + 1;
        u64::try_from(gross).unwrap_or(u64::MAX)
    }
}

/// **The least a route delivers**: the quote's output less a fee of
/// `fee_bps` taken from it, then lowered by the slippage, each rounded
/// down, and never less than one atom: the program's destination box
/// starts above zero.
pub(crate) fn min_return(out: u64, slippage_bps: u32, fee_bps: u16) -> u64 {
    let net = u128::from(out) * (BPS - u128::from(fee_bps)) / BPS;
    let least = net * BPS.saturating_sub(u128::from(slippage_bps)) / BPS;
    // Never above `out`: it fits.
    (least as u64).max(1)
}

/// **What a route takes and delivers, the fee in it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Amounts {
    /// What the wallet gives as quoted: the first step's input, with the
    /// fee where it is taken on the input.
    pub deposit: u64,
    /// The floor of the destination: exact-in, the quote's output less
    /// the fee and the slippage; exact-out, the output asked, exactly.
    pub min_return: u64,
    /// The header's seed: the deposit exact-in, the most the wallet
    /// accepted to give exact-out ([`max_in`] of the deposit).
    pub seed: u64,
    /// What the wallet receives as quoted: the last step's output, less a
    /// fee taken on it.
    pub amount_out: u64,
}

impl Amounts {
    /// The amounts of a route whose first step takes `first` and whose
    /// last delivers `last`.
    ///
    /// A quote that priced the fee ([`Charge::priced`]) said what the
    /// wallet gives; the route's steps must add up to it, or the route is
    /// declined (`platform_fee`): the build delivers the numbers the quote
    /// served and no other.
    pub fn of(
        mode: Mode,
        slippage_bps: u32,
        charge: Option<&Charge>,
        first: u64,
        last: u64,
    ) -> Result<Amounts, Declined> {
        let slip = slippage_bps;
        let (deposit, min_return, amount_out) = match (mode, charge) {
            (Mode::ExactIn, None) => (first, min_return(last, slip, 0), last),
            (Mode::ExactIn, Some(fee)) if fee.on_input => match fee.priced {
                Some(deposit) if deposit.checked_sub(fee.on(deposit)) == Some(first) => {
                    (deposit, min_return(last, slip, 0), last)
                }
                Some(_) => {
                    return Err(Declined::PlatformFee(
                        "the quote's input less the fee is not the first step's input",
                    ))
                }
                // Asked only at the build: the wallet gives the first
                // step's input as quoted, the program takes the fee out
                // of it, the first step swaps the rest, and the floor
                // makes room for the fee.
                None => (first, min_return(last, slip, fee.bps), last),
            },
            (Mode::ExactIn, Some(fee)) => {
                if fee.priced.is_some_and(|deposit| deposit != first) {
                    return Err(Declined::PlatformFee(
                        "the quote's input is not the first step's input",
                    ));
                }
                let net = last - fee.on(last);
                (first, min_return(net, slip, 0), net)
            }
            (Mode::ExactOut, charge) => {
                let deposit = charge.map_or(first, |fee| fee.gross_in(first));
                if charge
                    .and_then(|fee| fee.priced)
                    .is_some_and(|priced| priced != deposit)
                {
                    return Err(Declined::PlatformFee(
                        "the quote's input is not the deposit an exact-out with its fee takes",
                    ));
                }
                (deposit, last.max(1), last)
            }
        };
        let seed = match mode {
            Mode::ExactIn => deposit,
            Mode::ExactOut => max_in(deposit, slippage_bps),
        };
        Ok(Amounts {
            deposit,
            min_return,
            seed,
            amount_out,
        })
    }
}

/// **Where the fee is paid**: the wallet's token account of the mint of
/// the side it is taken on, or the wallet itself on a side that is native
/// SOL, where the program pays it with a transfer of lamports.
///
/// A wallet the request says is not on chain, paid in lamports a fee under
/// what keeps an account of no data alive, would be created under its
/// rent: the runtime refuses the whole transaction after the swap ran, its
/// fee paid. It is declined here instead (`platform_fee`). `least` is the
/// smallest fee the transaction can pay; a wallet that exists takes any.
pub(crate) fn account(
    charge: &Charge,
    side: Side,
    least: u64,
    wallet: &dyn WalletFacts,
    rent_per_byte: u64,
    addresses: &mut Atas,
) -> Result<Address, Declined> {
    if side.native {
        let alive = dad_token::rent::exempt(0, rent_per_byte);
        let absent = wallet.fact(&charge.wallet) == Fact::Absent;
        if absent && least > 0 && least < alive {
            return Err(Declined::PlatformFee(
                "the fee in SOL would open the fee wallet under the rent an account needs",
            ));
        }
        return Ok(charge.wallet);
    }
    addresses
        .ata(&charge.wallet, &side.token_program, &side.mint)
        .map(|(account, _)| account)
        .ok_or(Declined::PlatformFee("the fee wallet has no token account"))
}

/// **The side a fee is taken on**, as the route trades it: its mint, the
/// mint's token program, and whether the route pays it as native SOL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Side {
    pub mint: Address,
    pub token_program: Address,
    pub native: bool,
}

/// The smallest fee a transaction pays: on the input, the fee of the
/// deposit (exact-in pays exactly that, exact-out at least); on the
/// output, the fee of the floor, under which the program delivers
/// nothing.
pub(crate) fn least(charge: &Charge, deposit: u64, min_return: u64) -> u64 {
    if charge.on_input {
        charge.on(deposit)
    } else {
        charge.on(min_return)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn charge(bps: u16, on_input: bool, priced: Option<u64>) -> Charge {
        Charge {
            wallet: Address::new_from_array([7; 32]),
            bps,
            on_input,
            priced,
        }
    }

    /// The least deposit that leaves the first step its input, at every
    /// fee and over the edges of the rounding.
    #[test]
    fn the_gross_input_is_the_least_that_leaves_the_first_step_its_input() {
        for bps in [1u16, 7, 30, 100, 999, 1_000] {
            let fee = charge(bps, true, None);
            for first in (1u64..3_000).chain([u64::MAX / 2, 1 << 40]) {
                let gross = fee.gross_in(first);
                assert_eq!(gross - fee.on(gross), first, "{bps} {first}");
                assert!(
                    gross - 1 - fee.on(gross - 1) < first,
                    "{bps} {first}: not the least"
                );
            }
        }
        assert_eq!(charge(100, true, None).gross_in(0), 0);
    }

    /// One percent of 199 and of 200 both leave 198: the deposit is the
    /// one the quote served, and a deposit that does not leave the first
    /// step its input is declined.
    #[test]
    fn a_priced_fee_keeps_the_deposit_the_quote_served() {
        for deposit in [199, 200] {
            let fee = charge(100, true, Some(deposit));
            let amounts = Amounts::of(Mode::ExactIn, 50, Some(&fee), 198, 10_000).unwrap();
            assert_eq!((amounts.deposit, amounts.seed), (deposit, deposit));
            assert_eq!(amounts.min_return, 9_950);
        }
        let fee = charge(100, true, Some(201));
        assert_eq!(
            Amounts::of(Mode::ExactIn, 50, Some(&fee), 198, 10_000).map(|a| a.deposit),
            Err(Declined::PlatformFee(
                "the quote's input less the fee is not the first step's input"
            ))
        );
    }

    #[test]
    fn the_floor_has_room_for_a_fee_the_quote_did_not_price() {
        // 10,000 less 1 % is 9,900; less 50 bps 9,850.5, rounded down.
        let fee = charge(100, true, None);
        let amounts = Amounts::of(Mode::ExactIn, 50, Some(&fee), 5_000, 10_000).unwrap();
        assert_eq!(
            (amounts.deposit, amounts.min_return, amounts.amount_out),
            (5_000, 9_850, 10_000)
        );
        // On the output: the wallet receives the rest, and the floor is
        // on it.
        let fee = charge(100, false, None);
        let amounts = Amounts::of(Mode::ExactIn, 50, Some(&fee), 5_000, 10_000).unwrap();
        assert_eq!(
            (amounts.deposit, amounts.min_return, amounts.amount_out),
            (5_000, 9_850, 9_900)
        );
    }

    /// Exact-out: the floor is the output asked, the deposit the gross of
    /// the first step's input, and the seed the most the slippage accepts.
    #[test]
    fn an_exact_out_seeds_its_cap_and_floors_its_output() {
        let amounts = Amounts::of(Mode::ExactOut, 100, None, 5_000, 777).unwrap();
        assert_eq!(
            (amounts.deposit, amounts.min_return, amounts.seed),
            (5_000, 777, 5_050)
        );
        let fee = charge(100, true, None);
        let amounts = Amounts::of(Mode::ExactOut, 100, Some(&fee), 5_000, 777).unwrap();
        assert_eq!(amounts.deposit, fee.gross_in(5_000));
        assert_eq!(amounts.seed, max_in(amounts.deposit, 100));
    }

    #[test]
    fn the_floor_is_never_zero() {
        assert_eq!(min_return(0, 50, 0), 1);
        assert_eq!(min_return(10_000, 10_000, 0), 1);
        assert_eq!(min_return(10_000, u32::MAX, 0), 1);
        assert_eq!(min_return(u64::MAX, 0, 0), u64::MAX);
    }
}
