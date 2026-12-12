//! **A walk laid answers as the loop**, to the atom and to the refusal: on
//! walks drawn bin by bin, some with nothing to sell the swap, some with
//! orders, a few or hundreds of them, under a fee that moves with the bins
//! and one that does not, at what every mark sums to and the amounts about
//! it, under each of the three things the clock does to the references.

use super::*;
use crate::accounts::FeeParameters;
use crate::price::{Start, Swap};

/// A generator of numbers: the same ones every run.
struct Draws(u64);

impl Draws {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn sized(&mut self, bits: u64) -> u64 {
        self.next() >> (64 - bits) >> self.below(bits)
    }
}

/// A walk of `count` bins from bin zero that way, its price of any size.
fn drawn(draws: &mut Draws, swap_for_y: bool, count: i32) -> Vec<(i32, Bin)> {
    let price = 1u128 << (40 + draws.below(50)) | u128::from(draws.next() >> 24);
    let bits = 1 + draws.below(50);
    let sparse = 1 + draws.below(4);
    let orders = draws.below(6);
    (0..count)
        .map(|n| {
            let id = if swap_for_y { -n } else { n };
            let held = draws.below(sparse) == 0;
            let ordered = held && draws.below(6) < orders / 4;
            let mut some = |there: bool| if there { draws.sized(bits) } else { 0 };
            let bin = Bin {
                amount_x: some(held),
                amount_y: some(held),
                price: price + (price >> 10) * n as u128,
                open_orders: some(ordered),
                processed_orders: some(ordered),
                ask_side: !swap_for_y,
            };
            (id, bin)
        })
        .collect()
}

fn parameters(draws: &mut Draws) -> FeeParameters {
    FeeParameters {
        base_factor: draws.sized(16) as u16,
        filter_period: 30,
        decay_period: 600,
        reduction_factor: 5_000,
        variable_fee_control: if draws.below(4) == 0 {
            0
        } else {
            draws.sized(24) as u32
        },
        max_volatility_accumulator: draws.sized(20) as u32,
        protocol_share: 500,
        base_fee_power_factor: draws.below(2) as u8,
        volatility_accumulator: draws.sized(18) as u32,
        volatility_reference: draws.sized(18) as u32,
        index_reference: draws.below(60) as i32 - 30,
        last_update_timestamp: 1_000,
    }
}

/// `swap` over `bins`, to its end or the walk's.
fn walked(mut swap: Swap, bins: &[(i32, Bin)], over: bool) -> Result<Walked, Refusal> {
    for (id, bin) in bins {
        if swap.done() {
            break;
        }
        swap.cross(*id, bin)?;
    }
    // Where the walk is not over, another array comes.
    if !swap.done() && !over {
        return Err(Refusal::Unsupported("the walk goes on"));
    }
    swap.finish()
}

#[test]
fn a_walk_laid_answers_as_the_loop() {
    let mut draws = Draws(0x9e37_79b9_7f4a_7c15);
    // Ends read from the first bin, from a mark, in the loop from its
    // start and from a mark, and refusals.
    let mut seen = [0u32; 5];
    let mut most = 0;
    for round in 0..400u32 {
        let swap_for_y = round.is_multiple_of(2);
        let count = [1, 3, 12, 40, 150, 400][round as usize % 6];
        let bins = drawn(&mut draws, swap_for_y, count);
        let over = draws.below(3) != 0;
        let parameters = parameters(&mut draws);
        let orders = draws.below(4) != 0;
        let fees = REGIMES.map(|regime| Fees::within(&parameters, 20, 0, regime).unwrap());
        let moves = parameters.variable_fee_control > 0;
        let mut builder = Builder::new();
        builder.lay(swap_for_y, orders, &fees, moves, |layer| {
            bins.iter().all(|(id, bin)| layer.bin(*id, bin)) && over
        });
        let ways = builder.done();
        let path = &ways.paths[usize::from(!swap_for_y)];
        most = most.max(path.marks);
        for (regime, fees) in REGIMES.into_iter().zip(&fees) {
            // The first bin that sells is where a swap of no size stops.
            if let Some((price, id)) = ways.next(swap_for_y) {
                let mut spot = Swap::spot(&Start {
                    fees: *fees,
                    swap_for_y,
                    fee_on_input: true,
                    orders,
                    exact_in: true,
                    amount: 1,
                });
                let sells = bins.iter().find(|(id, bin)| {
                    spot.cross(*id, bin).unwrap();
                    spot.done()
                });
                assert_eq!(sells.map(|(id, _)| *id), Some(id));
                assert_eq!(spot.found(), fees.rate(id).map(|rate| (price, rate)));
            }
            let mut amounts = vec![1, 2, 1_000, u64::MAX];
            amounts.extend((0..20).map(|_| draws.sized(63) + 1));
            let sums = path.sums[regime as usize].into();
            for at in 0..usize::from(path.marks) {
                let sum = sum(&ways.lines()[sums..], at).unwrap();
                amounts.extend((0..6).map(|n| sum.saturating_sub(2).saturating_add(n)));
            }
            for amount in amounts.into_iter().filter(|amount| *amount > 0) {
                let swap = Swap::new(&Start {
                    fees: *fees,
                    swap_for_y,
                    fee_on_input: true,
                    orders,
                    exact_in: true,
                    amount,
                });
                let want = walked(swap.clone(), &bins, over);
                let (asked, kind) = match ways.ask(swap_for_y, fees, amount) {
                    Ok(Asked::Ends(walked)) => (Ok(walked), usize::from(walked.turns > 1)),
                    Ok(Asked::On(None)) => (walked(swap, &bins, over), 2),
                    Ok(Asked::On(Some(from))) => {
                        let mut swap = swap;
                        swap.resume(&from).unwrap();
                        let rest = &bins[usize::from(from.passed).min(bins.len())..];
                        (walked(swap, rest, over), 3)
                    }
                    Err(refusal) => (Err(refusal), 4),
                };
                assert_eq!(asked, want, "{round} {regime:?} {amount}");
                seen[kind] += 1;
            }
        }
    }
    assert!(seen.iter().all(|n| *n > 500), "{seen:?}");
    assert!(usize::from(most) == MARKS, "{most}");
}

/// **What is laid is counted at what it holds**, and a bin takes the same
/// lines whatever its walk: 64 bytes each, with one for the reference
/// counts; one lane where no rate moves, three where one does.
#[cfg(target_pointer_width = "64")]
#[test]
fn what_is_laid_is_counted_at_what_it_holds() {
    let mut draws = Draws(7);
    let mut parameters = parameters(&mut draws);
    let bin = Bin {
        amount_x: 0,
        amount_y: 1_000,
        price: 1 << 64,
        open_orders: 0,
        processed_orders: 0,
        ask_side: false,
    };
    for (control, lanes) in [(0, 1), (7_500, 3)] {
        parameters.variable_fee_control = control;
        let fees = REGIMES.map(|regime| Fees::within(&parameters, 20, 0, regime).unwrap());
        for (bins, marks) in [
            (1, 1),
            (8, 8),
            (9, 9),
            (16, 9),
            (17, 10),
            (256, 39),
            (400, 39),
        ] {
            let mut builder = Builder::new();
            builder.lay(true, false, &fees, control > 0, |layer| {
                (0..bins).all(|n| layer.bin(-n, &bin))
            });
            let ways = builder.done();
            let lines = lanes * usize::div_ceil(marks, 8) + marks + 1;
            assert_eq!(ways.lines().len(), lines, "{bins}");
            assert_eq!(ways.bytes(), 64 * (lines + 1));
            assert_eq!(ways.paths[0].over, bins <= 256);
        }
    }
    // A walk each bin of which has a rate of its own in each lane is laid
    // for its work, four a bin: eighty bins, of those that would be 256.
    parameters.max_volatility_accumulator = u32::MAX;
    parameters.volatility_reference = 1;
    parameters.volatility_accumulator = 10;
    parameters.index_reference = -7;
    let fees = REGIMES.map(|regime| Fees::within(&parameters, 20, 0, regime).unwrap());
    let mut builder = Builder::new();
    builder.lay(false, false, &fees, true, |layer| {
        (0..400).all(|n| {
            let bin = Bin {
                amount_x: 1_000,
                ..bin
            };
            layer.bin(n, &bin)
        })
    });
    let ways = builder.done();
    let path = &ways.paths[1];
    let last = usize::from(path.at) + usize::from(path.marks);
    let turns = usize::from(Mark::of(&ways.lines()[last]).turns);
    assert_eq!((turns, path.over), (WORK / 4, false));
    assert_eq!(Ways::none().bytes(), 0);
}
