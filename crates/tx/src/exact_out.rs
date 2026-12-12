//! **How an exact-out route of more than one step is built**, and so what
//! the wallet spends on it.
//!
//! Amounts flow forward only: what the first step buys is fixed when the
//! transaction is built, and the steps after it swap exactly that. So an
//! exact-out route was a chain of exact-in steps fed with the most the
//! wallet accepted, and spent all of it, whatever the quote said.
//!
//! Where the first step's venue pins its output, the route is built
//! another way: the first step is the venue's pinned-output instruction,
//! asked for what the second step needs and a little more. The wallet then
//! spends what that costs, the quote and about the margin, and no more
//! than its cap, which the first venue enforces.
//!
//! The one rule here is read by whoever builds the route and by whoever
//! ranks routes before one is built: a route that spends its cap is dearer
//! than its quoted input says. It holds the two conditions a build adds to
//! the margin and the headroom, so that the two read it alike
//! ([`ExactOutRoute::head`]):
//!
//! - **no mint crossed twice**: a route back to the mint it starts from,
//!   or through a middle mint twice, has one account for that mint, and a
//!   pinned head on it was never measured;
//! - **no mint that withholds**: where a transfer of a mint of the route
//!   may withhold a fee, what the head pins and what reaches the next step
//!   differ by the fee. A mint whose bytes are not held may withhold.
//!
//! Either keeps the chain fed with the cap.

use dad_venue::{max_in, Mode};

use crate::quote;

/// **The most the pinned first step buys over what the next step needs**,
/// in basis points.
///
/// With no margin, a tick against a later step between the quote and the
/// landing leaves the output under what was asked, and the route reverts.
/// With the margin the wallet spends about that much more than the quoted
/// input at a still market, and receives it as output past what it asked.
///
/// The margin is half the slippage, whole basis points rounded down, up to
/// this number: the first venue keeps the cap the whole slippage gives, so
/// that step may still cost over its quote what the margin leaves. With
/// the whole slippage as margin the raised output would cost the cap or
/// more at a still market, and the venue would refuse it.
///
/// A starting value with no measurement behind it.
pub const TAIL_MARGIN_BPS: u32 = 25;

/// **The least room a route's input must have under its cap for its first
/// step to be pinned**, in atoms of the input mint: the cap less the
/// quoted input.
///
/// The pinned first step needs about half of what the slippage gives,
/// plus what the venue's price impact adds on the margin and the atoms its
/// arithmetic rounds up. Under sixteen atoms the amounts are dust, an atom
/// weighs more than the slippage, and the route keeps the chain, which
/// lands on them.
pub const MIN_HEADROOM_ATOMS: u64 = 16;

/// The margin the pinned first step buys, in basis points: half the
/// slippage rounded down, at most [`TAIL_MARGIN_BPS`]. Zero at a slippage
/// of 0 or 1.
pub const fn margin_bps(slippage_bps: u32) -> u32 {
    let half = slippage_bps / 2;
    if half < TAIL_MARGIN_BPS {
        half
    } else {
        TAIL_MARGIN_BPS
    }
}

/// **What the first step pins as its output**: `need`, the input the quote
/// gives the next step, and [`margin_bps`] of it more, rounded down to the
/// atom. `None` where the route keeps its chain fed with the cap:
///
/// - no margin to buy: a slippage of 0 or 1 basis points, or a margin
///   under one atom of `need`;
/// - a cap less than [`MIN_HEADROOM_ATOMS`] over the quoted input, or
///   under it;
/// - a pin past a `u64`.
pub fn pin(need: u64, slippage_bps: u32, quoted_in: u64, cap_in: u64) -> Option<u64> {
    if cap_in.checked_sub(quoted_in)? < MIN_HEADROOM_ATOMS {
        return None;
    }
    // At most a four-hundredth of `need`: it fits.
    let margin = (u128::from(need) * u128::from(margin_bps(slippage_bps)) / 10_000) as u64;
    if margin == 0 {
        return None;
    }
    need.checked_add(margin)
}

/// **An exact-out route, as whoever builds it reads it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExactOutRoute {
    pub steps: usize,
    /// **The route crosses a mint twice**: it ends on the mint it starts
    /// from (a cycle), or goes through a middle mint twice.
    pub cycle: bool,
    /// The first step's venue pins its output on the side that step
    /// trades ([`dad_venue::Info::pins`]).
    pub first_pins: bool,
    pub slippage_bps: u32,
    /// The route's quoted input.
    pub quoted_in: u64,
    /// The most the wallet accepted to spend: the quoted input raised by
    /// the slippage.
    pub cap_in: u64,
    /// What the second step takes. Not read on one step.
    pub need: u64,
}

impl ExactOutRoute {
    /// The route of a checked quote ([`quote::route`]), with whether its
    /// first step's venue pins its output on the side that step trades.
    /// `None` for a quote that is not exact-out.
    pub fn of(route: &quote::Route, first_pins: bool) -> Option<ExactOutRoute> {
        // The mints in the order the steps cross them, the input first.
        let mints =
            || std::iter::once(route.input_mint).chain(route.steps.iter().map(|s| s.output_mint));
        let twice = mints()
            .enumerate()
            .any(|(at, mint)| mints().skip(at + 1).any(|later| later == mint));
        (route.mode == Mode::ExactOut).then(|| ExactOutRoute {
            steps: route.steps.len(),
            cycle: twice,
            first_pins,
            slippage_bps: route.slippage_bps,
            quoted_in: route.in_amount,
            cap_in: route.threshold,
            need: route.steps.get(1).map_or(0, |second| second.in_amount),
        })
    }

    /// **What the first step of several pins as its output**, or
    /// `None` where the route is the chain fed with the cap: a first step
    /// whose venue does not pin that side, a route that crosses a mint
    /// twice, and the amounts [`pin`] leaves to the chain. `None` on one
    /// step too, which pins its own output and has no step after it.
    ///
    /// The margin and the headroom alone: [`ExactOutRoute::head`] adds
    /// what the mints withhold.
    pub fn first_pin(&self) -> Option<u64> {
        if self.steps < 2 || self.cycle || !self.first_pins {
            return None;
        }
        pin(self.need, self.slippage_bps, self.quoted_in, self.cap_in)
    }

    /// **Which leg of the route pins its output, as it is built**, given
    /// whether a mint of the route may withhold a transfer fee
    /// (`withholds`): one step alone where its venue pins that side; the
    /// first of several with [`ExactOutRoute::first_pin`] where no mint
    /// withholds; else none, the chain fed with the cap.
    pub fn head(&self, withholds: bool) -> Head {
        if self.steps == 1 {
            return if self.first_pins {
                Head::Alone
            } else {
                Head::Chain
            };
        }
        match self.first_pin() {
            Some(out) if !withholds => Head::Pinned(out),
            _ => Head::Chain,
        }
    }

    /// Whether the route is built fed with the cap and spends all of it
    /// ([`Head::Chain`]).
    pub fn spends_cap(&self, withholds: bool) -> bool {
        self.head(withholds) == Head::Chain
    }

    /// **What the wallet spends on the route**, at the state it was quoted
    /// on, as it is built ([`ExactOutRoute::head`]): the cap on the chain;
    /// the quoted input on one step that pins; with the first of several
    /// pinned, the quoted input raised by the margin and never past the
    /// cap.
    ///
    /// On one step that pins, the quoted input is what is said, also for a
    /// cap under it: such a route is not one its venue fills.
    pub fn spend(&self, withholds: bool) -> u64 {
        match self.head(withholds) {
            Head::Chain => self.cap_in,
            Head::Alone => self.quoted_in,
            Head::Pinned(_) => {
                max_in(self.quoted_in, margin_bps(self.slippage_bps)).min(self.cap_in)
            }
        }
    }
}

/// **Which leg of a route pins its output** ([`ExactOutRoute::head`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Head {
    /// Every leg exact-in: an exact-in route, or an exact-out fed with the
    /// most the wallet accepted, which it spends whole.
    Chain,
    /// The route's one step pins the route's output.
    Alone,
    /// The first of several steps pins this output: what the second needs
    /// and the margin.
    Pinned(u64),
}

impl Head {
    /// Whether leg `step` is its venue's pinned-output instruction.
    pub fn pins(self, step: usize) -> bool {
        step == 0 && self != Head::Chain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The route of a checked quote: its steps, its two amounts, what its
    /// second step takes, and whether it comes back to its own mint.
    #[test]
    fn a_checked_quote_is_read_as_its_route() {
        let key = |n: u8| solana_address::Address::new_from_array([n; 32]);
        let step = |input: u8, output: u8, in_amount: u64| quote::Step {
            pool: key(100 + input),
            input_mint: key(input),
            output_mint: key(output),
            in_amount,
            out_amount: 7,
            walk_steps: None,
        };
        let checked = quote::Route {
            input_mint: key(1),
            output_mint: key(3),
            in_amount: 5_000_000,
            out_amount: 7,
            threshold: 5_250_000,
            mode: Mode::ExactOut,
            slippage_bps: 500,
            steps: vec![step(1, 2, 5_000_000), step(2, 3, 1_000_000)],
        };
        assert_eq!(ExactOutRoute::of(&checked, true), Some(route(2, true)));
        assert_eq!(ExactOutRoute::of(&checked, false), Some(route(2, false)));
        // One step: nothing is needed after it.
        let one = quote::Route {
            steps: vec![step(1, 3, 5_000_000)],
            ..checked.clone()
        };
        assert_eq!(
            ExactOutRoute::of(&one, true),
            Some(ExactOutRoute {
                need: 0,
                ..route(1, true)
            })
        );
        // A route back to its own mint.
        let cycle = quote::Route {
            output_mint: key(1),
            steps: vec![step(1, 2, 5_000_000), step(2, 1, 1_000_000)],
            ..checked.clone()
        };
        assert!(ExactOutRoute::of(&cycle, true).unwrap().cycle);
        // A route through a middle mint twice crosses a mint twice too.
        let middle_twice = quote::Route {
            steps: vec![
                step(1, 2, 5_000_000),
                step(2, 4, 1_000_000),
                step(4, 2, 900_000),
            ],
            ..checked.clone()
        };
        assert!(ExactOutRoute::of(&middle_twice, true).unwrap().cycle);
        assert!(!ExactOutRoute::of(&checked, true).unwrap().cycle);
        // An exact-in quote is no exact-out route.
        let exact_in = quote::Route {
            mode: Mode::ExactIn,
            ..checked
        };
        assert_eq!(ExactOutRoute::of(&exact_in, true), None);
    }

    #[test]
    fn the_margin_is_half_the_slippage_up_to_twenty_five() {
        for (slippage, margin) in [
            (0, 0),
            (1, 0),
            (2, 1),
            (3, 1),
            (10, 5),
            (49, 24),
            (50, 25),
            (51, 25),
            (500, 25),
            (u32::MAX, 25),
        ] {
            assert_eq!(margin_bps(slippage), margin, "{slippage}");
        }
        assert_eq!((TAIL_MARGIN_BPS, MIN_HEADROOM_ATOMS), (25, 16));
    }

    /// The pin is what the next step needs and the margin on it, rounded
    /// down; with no margin to buy, or no room under the cap, there is
    /// none.
    #[test]
    fn the_pin_is_the_need_and_its_margin() {
        // 25 basis points of 1,000,000.
        assert_eq!(pin(1_000_000, 500, 5_000_000, 5_250_000), Some(1_002_500));
        assert_eq!(pin(1_000_000, 50, 5_000_000, 5_025_000), Some(1_002_500));
        // Half of ten.
        assert_eq!(pin(1_000_000, 10, 5_000_000, 5_005_000), Some(1_000_500));
        // Rounded down: 25 basis points of 799 is 1.9975.
        assert_eq!(pin(799, 500, 5_000_000, 5_250_000), Some(800));
        // No margin: a slippage of 0 or 1, or a margin under an atom.
        assert_eq!(pin(1_000_000, 0, 5_000_000, 5_250_000), None);
        assert_eq!(pin(1_000_000, 1, 5_000_000, 5_250_000), None);
        assert_eq!(pin(399, 500, 5_000_000, 5_250_000), None);
        assert_eq!(pin(400, 500, 5_000_000, 5_250_000), Some(401));
        assert_eq!(pin(0, 500, 5_000_000, 5_250_000), None);
        // Sixteen atoms of room under the cap, and no less; a cap under
        // the quote is none.
        assert_eq!(pin(1_000_000, 500, 5_000_000, 5_000_016), Some(1_002_500));
        assert_eq!(pin(1_000_000, 500, 5_000_000, 5_000_015), None);
        assert_eq!(pin(1_000_000, 500, 5_000_000, 4_999_999), None);
        // A pin past a u64.
        assert_eq!(pin(u64::MAX, 500, 0, u64::MAX), None);
        assert_eq!(
            pin(u64::MAX / 2, 500, 0, u64::MAX),
            Some(u64::MAX / 2 + (u64::MAX / 2) / 400)
        );
    }

    fn route(steps: usize, first_pins: bool) -> ExactOutRoute {
        ExactOutRoute {
            steps,
            cycle: false,
            first_pins,
            slippage_bps: 500,
            quoted_in: 5_000_000,
            cap_in: 5_250_000,
            need: 1_000_000,
        }
    }

    /// One step spends its quote where the venue pins and its cap where
    /// it does not; several steps spend the quote and the margin with the
    /// first one pinned, and the cap otherwise.
    #[test]
    fn a_route_spends_its_quote_its_margin_or_its_cap() {
        let one = route(1, true);
        assert_eq!(
            (one.first_pin(), one.spends_cap(false), one.spend(false)),
            (None, false, 5_000_000)
        );
        let one = route(1, false);
        assert_eq!(
            (one.first_pin(), one.spends_cap(false), one.spend(false)),
            (None, true, 5_250_000)
        );
        for steps in [2, 3] {
            let pinned = route(steps, true);
            assert_eq!(pinned.first_pin(), Some(1_002_500));
            assert!(!pinned.spends_cap(false));
            // 5,000,000 and 25 basis points.
            assert_eq!(pinned.spend(false), 5_012_500);
            let chain = route(steps, false);
            assert_eq!(
                (
                    chain.first_pin(),
                    chain.spends_cap(false),
                    chain.spend(false)
                ),
                (None, true, 5_250_000)
            );
            let cycle = ExactOutRoute {
                cycle: true,
                ..route(steps, true)
            };
            assert_eq!((cycle.first_pin(), cycle.spend(false)), (None, 5_250_000));
        }
        // At ten basis points the margin is five, and the spend with it.
        let tight = ExactOutRoute {
            slippage_bps: 10,
            cap_in: 5_005_000,
            ..route(2, true)
        };
        assert_eq!(
            (tight.first_pin(), tight.spend(false)),
            (Some(1_000_500), 5_002_500)
        );
        // No margin, or dust: the chain, and the cap.
        let none = ExactOutRoute {
            slippage_bps: 1,
            cap_in: 5_000_500,
            ..route(2, true)
        };
        assert_eq!(
            (none.first_pin(), none.spends_cap(false), none.spend(false)),
            (None, true, 5_000_500)
        );
        let dust = ExactOutRoute {
            need: 100,
            ..route(2, true)
        };
        assert_eq!((dust.first_pin(), dust.spend(false)), (None, 5_250_000));
        // Four steps are several too: the rule asks for more than one.
        let four = route(4, true);
        assert_eq!(
            (four.first_pin(), four.spend(false)),
            (Some(1_002_500), 5_012_500)
        );
        // One step that pins says its quote, whatever its cap.
        let under = ExactOutRoute {
            cap_in: 4_000_000,
            ..route(1, true)
        };
        assert_eq!(
            (under.spends_cap(false), under.spend(false)),
            (false, 5_000_000)
        );
        // The spend never passes the cap.
        let narrow = ExactOutRoute {
            cap_in: 5_000_016,
            ..route(2, true)
        };
        assert_eq!(
            (narrow.first_pin(), narrow.spend(false)),
            (Some(1_002_500), 5_000_016)
        );
    }

    /// **The head is the build's**: one step pins alone where its venue
    /// pins, whatever its mints; the first of several pins only where no
    /// mint of the route withholds and it crosses no mint twice; every
    /// other route is the chain, and spends its cap.
    #[test]
    fn the_head_holds_the_two_conditions_a_build_adds() {
        for steps in 1..=4 {
            for first_pins in [false, true] {
                for cycle in [false, true] {
                    for withholds in [false, true] {
                        let at = ExactOutRoute {
                            cycle,
                            ..route(steps, first_pins)
                        };
                        let want = if steps == 1 {
                            if first_pins {
                                Head::Alone
                            } else {
                                Head::Chain
                            }
                        } else if first_pins && !cycle && !withholds {
                            Head::Pinned(1_002_500)
                        } else {
                            Head::Chain
                        };
                        let head = at.head(withholds);
                        assert_eq!(head, want, "{at:?} withholds {withholds}");
                        assert_eq!(at.spends_cap(withholds), head == Head::Chain);
                        let spend = match head {
                            Head::Chain => 5_250_000,
                            Head::Alone => 5_000_000,
                            Head::Pinned(_) => 5_012_500,
                        };
                        assert_eq!(at.spend(withholds), spend, "{at:?}");
                        assert_eq!(head.pins(0), head != Head::Chain);
                        assert!(!head.pins(1));
                    }
                }
            }
        }
    }
}
