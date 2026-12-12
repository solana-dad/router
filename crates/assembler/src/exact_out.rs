//! **How an exact-out route is built**: which of its legs pins its output,
//! decided once, before a leg is built.
//!
//! - One step on a venue that pins its output on that side
//!   ([`dad_venue::Info::pins`]): the leg is the venue's pinned-output
//!   instruction, sent as it is, and the wallet spends what the output
//!   costs, at most its quoted input raised by the slippage.
//! - Two steps or more, where the first step's venue pins and the rule of
//!   [`dad_tx::exact_out`] gives a pin: the first leg pins what the second
//!   step needs and a margin ([`dad_tx::exact_out::pin`]), and the legs
//!   after it swap exactly what the first delivered. The wallet spends
//!   about the quoted input and the margin.
//! - Otherwise every leg is exact-in, fed with the most the wallet
//!   accepted, which it spends whole (`spendsThreshold`).
//!
//! The rule is [`ExactOutRoute::head`], the one the search ranks exact-out
//! routes by what each spends with: the margin and the headroom, and the
//! two conditions a build adds, no mint crossed twice (a cycle has one
//! net box, and a pinned head on it was never measured) and no mint of
//! the route that withholds a transfer fee (the pin and what reaches the
//! middle account would differ by the fee). The build reads the route
//! from its steps ([`route`]) and whether a mint withholds from what each
//! step holds of its mints ([`withholds`]): a mint whose bytes are not
//! held may withhold, and keeps the chain. A route the search serves
//! moves no mint it does not read, and reads each as this does.
//!
//! **A head chosen is built or declined, never replaced.** Where the
//! pinned first leg does not build (its module declines it, it is past
//! what a message carries), the build answers that decline with its
//! label. It does not fall back in silence to the chain fed with the cap,
//! which would spend the cap where the route was ranked, and served, as
//! spending its quote and the margin.

use dad_token::address::TOKEN_PROGRAM;
use dad_tx::exact_out::ExactOutRoute;
pub(crate) use dad_tx::exact_out::Head;
use dad_venue::{max_in, Accounts, Address, Held, Mode};

use crate::PlannedStep;

/// **The route spends the most the wallet accepted**, whatever its quote:
/// an exact-out built as the chain fed with its cap.
pub(crate) fn spends_cap(head: Head, mode: Mode) -> bool {
    mode == Mode::ExactOut && head == Head::Chain
}

/// **The route as [`dad_tx::exact_out`] reads it**: its steps, whether it
/// crosses a mint twice, whether the first step's venue pins that side,
/// the slippage, the quoted deposit and its cap, and what the second step
/// takes.
pub(crate) fn route(steps: &[PlannedStep<'_>], slippage_bps: u32, deposit: u64) -> ExactOutRoute {
    let first_pins = steps.first().is_some_and(|first| {
        first
            .pool
            .info()
            .pins(&first.pool.pair(), &first.step.input)
    });
    ExactOutRoute {
        steps: steps.len(),
        cycle: crosses_a_mint_twice(steps),
        first_pins,
        slippage_bps,
        quoted_in: deposit,
        cap_in: max_in(deposit, slippage_bps),
        need: steps.get(1).map_or(0, |second| second.step.amount_in),
    }
}

/// **The head of a route**, from the route's mode, its steps, its slippage
/// and the deposit it was quoted at: [`ExactOutRoute::head`], with
/// whether a mint of the route may withhold ([`withholds`]).
pub(crate) fn head(mode: Mode, steps: &[PlannedStep<'_>], slippage_bps: u32, deposit: u64) -> Head {
    if mode != Mode::ExactOut {
        return Head::Chain;
    }
    let route = route(steps, slippage_bps, deposit);
    // Only a route that could pin its first of several steps reads the
    // mints' bytes: on any other the answer does not hang on them.
    let withholds = route.steps > 1 && route.first_pin().is_some() && any_withholds(steps);
    route.head(withholds)
}

/// The route's mints, input first, in the order the steps cross them.
fn mints<'a>(steps: &'a [PlannedStep<'a>]) -> impl Iterator<Item = Address> + 'a {
    steps
        .first()
        .map(|first| first.step.input)
        .into_iter()
        .chain(steps.iter().map(|planned| planned.step.output))
}

fn crosses_a_mint_twice(steps: &[PlannedStep<'_>]) -> bool {
    let mut seen: Vec<Address> = Vec::with_capacity(steps.len() + 1);
    for mint in mints(steps) {
        if seen.contains(&mint) {
            return true;
        }
        seen.push(mint);
    }
    false
}

/// Whether a mint of the route may withhold a transfer fee.
pub(crate) fn any_withholds(steps: &[PlannedStep<'_>]) -> bool {
    steps.iter().any(|planned| {
        [planned.step.input, planned.step.output]
            .iter()
            .any(|mint| withholds(planned, mint))
    })
}

/// **Whether a transfer of `mint` may withhold a fee**: a mint of the token
/// program never does; one of Token-2022 does where its bytes carry a fee
/// under either schedule, and may where they are not held or do not read.
pub(crate) fn withholds(planned: &PlannedStep<'_>, mint: &Address) -> bool {
    let program = planned
        .pool
        .pair()
        .side(mint)
        .map(|side| side.token_program);
    if program == Some(TOKEN_PROGRAM) {
        return false;
    }
    mint_withholds(planned.accounts, mint)
}

/// [`withholds`] on the mint's bytes alone.
pub(crate) fn mint_withholds(accounts: &dyn Accounts, mint: &Address) -> bool {
    match accounts.get(mint) {
        Held::Present(account) if account.owner == TOKEN_PROGRAM => false,
        Held::Present(account) => match dad_token::mint::transfer_fee_config(&account.data) {
            Ok(None) => false,
            Ok(Some(config)) => config.charges(None),
            Err(_) => true,
        },
        Held::Absent | Held::NotHeld => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_tx::exact_out::{margin_bps, pin, MIN_HEADROOM_ATOMS, TAIL_MARGIN_BPS};

    /// A small generator: the same numbers every run.
    struct Numbers(u64);

    impl Numbers {
        fn next(&mut self) -> u64 {
            // xorshift64*
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }

        /// A number of about `bits` bits, the edges more often.
        fn about(&mut self, bits: u32) -> u64 {
            let n = self.next();
            match n % 8 {
                0 => n % 4,
                1 => u64::MAX - n % 4,
                _ => n >> (64 - bits.clamp(1, 64)),
            }
        }
    }

    /// **The margin and the headroom are `dad_tx::exact_out`'s**, on four
    /// million exact-out routes of one to four steps: the head the build
    /// takes ([`ExactOutRoute::head`]) is the one an oracle written from
    /// the rule's words gives.
    /// The first of several steps pins what the second needs and the
    /// margin, half the slippage up to 25 basis points of the need,
    /// rounded down and at least an atom, where the deposit has sixteen
    /// atoms of room under its cap and the route crosses no mint twice and
    /// withholds nothing; one step pins where its venue does; every other
    /// route is the chain.
    #[test]
    fn the_margin_and_the_headroom_are_the_rule_of_dad_tx() {
        let mut numbers = Numbers(0x9e37_79b9_7f4a_7c15);
        let mut seen = [0u64; 3];
        for n in 0..4_000_000u64 {
            let slippage = match n % 4 {
                0 => (numbers.next() % 8) as u32,
                1 => (numbers.next() % 120) as u32,
                2 => (numbers.next() % 20_000) as u32,
                _ => numbers.next() as u32,
            };
            let bits = (numbers.next() % 64) as u32 + 1;
            let deposit = numbers.about(bits);
            let bits = (numbers.next() % 64) as u32 + 1;
            let need = numbers.about(bits);
            let flags = numbers.next();
            let route = ExactOutRoute {
                steps: 1 + (flags % 4) as usize,
                cycle: flags & 0x10 != 0 && flags & 0x20 != 0,
                first_pins: flags & 0x40 != 0 || flags & 0x80 != 0,
                slippage_bps: slippage,
                quoted_in: deposit,
                cap_in: max_in(deposit, slippage),
                need,
            };
            let withholds = flags & 0x700 == 0x700;
            let head = route.head(withholds);
            // The oracle, from the rule's words and no code of it.
            let half = u128::from(slippage / 2).min(25);
            let margin = u128::from(need) * half / 10_000;
            let cap = u128::from(deposit) * (10_000 + u128::from(slippage.min(10_000))) / 10_000;
            let cap = cap.min(u128::from(u64::MAX));
            let room = cap - u128::from(deposit) >= 16;
            let want = if route.steps == 1 {
                if route.first_pins {
                    Head::Alone
                } else {
                    Head::Chain
                }
            } else if route.first_pins
                && !route.cycle
                && !withholds
                && margin >= 1
                && room
                && u128::from(need) + margin <= u128::from(u64::MAX)
            {
                Head::Pinned((u128::from(need) + margin) as u64)
            } else {
                Head::Chain
            };
            assert_eq!(head, want, "{route:?} withholds {withholds}");
            seen[match head {
                Head::Chain => 0,
                Head::Alone => 1,
                Head::Pinned(_) => 2,
            }] += 1;
            // What the build pins is the rule's own number.
            if let Head::Pinned(out) = head {
                assert_eq!(Some(out), pin(need, slippage, deposit, route.cap_in));
                assert!(margin_bps(slippage) <= TAIL_MARGIN_BPS);
                assert!(route.cap_in - deposit >= MIN_HEADROOM_ATOMS);
            }
        }
        // Each answer was met, many times.
        assert!(seen.iter().all(|&n| n > 100_000), "{seen:?}");
    }
}
