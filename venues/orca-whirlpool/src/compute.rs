//! **What a swap burns**, as the number a leg declares.
//!
//! The program's burn is a sum of parts, and each part is something a leg
//! knows when it is built: which instruction it is, what is at the
//! addresses the program derives for itself, how many turns the quote
//! walked and toward which ticks, how many rewards the pool counts, what
//! the mints do on a transfer. Each part is declared at the most it was
//! measured to burn on the program, on the states it was measured on: the
//! recorded pools, walks written on them across every tick at seventeen
//! ticks from −443,000 to 443,000 and liquidities from 10⁴ to 10³², and
//! three rewards counted at operands over the whole of a u128. The sum is a number no swap of
//! the proofs exceeds (`conformance/tests/orca_whirlpool.rs`), and as
//! little above the burn as the parts allow. A state none of those is
//! may cost more: a turn's cost moves with the liquidity and the depth
//! together, and a reward's count with its operands.
//!
//! What moves the burn, and by how much:
//!
//! - **An address the program derives costs 1,500 units a try.** The
//!   oracle's, on every swap: the tries past the first are the bumps under
//!   255. A tick array's, where no account is at its address: the program
//!   derives it to see that the instruction names it, and stops at the
//!   first one that is not named.
//! - **A turn of the loop** costs by what it does. The price of its
//!   target tick is a product of one factor a set bit of the tick: cheap
//!   under zero, 233 units a bit from zero up. Crossing a tick of a
//!   dynamic array costs more than one of a fixed array. Under an adaptive
//!   fee a turn also prices the edge of its group of ticks.
//! - **Each reward** of the pool is counted forward to the clock once a
//!   swap, a product and a division whose cost is by their operands, and
//!   again at each tick a swap crosses.
//! - **Looking for the next initialized tick** costs a little for every
//!   place of an array it passes, more in a dynamic array.
//! - **The last turn** costs more where the price moves by an amount of
//!   token A: with the input pinned going down, with the output pinned
//!   going up.
//! - **A mint under Token-2022** costs by its extensions, and one that
//!   carries the transfer fee extension much more: the program writes a
//!   memo before the transfer and reads the fee several times. A
//!   destination that requires a memo on what it receives costs another.
//!
//! What is not in the number: the creation of a token account, which a
//! transaction's assembler counts, and what a caller's stale copy hides
//! (an array made since, an oracle's state, a destination's extension).

use crate::trade::Form;

/// The most a transaction has: what a leg built without its quote's turns
/// declares, "not known".
pub(crate) const UNITS_MOST: u32 = 1_400_000;

/// What the runtime charges to derive an address once.
const TRY: u32 = 1_500;

/// `swap` with nothing to derive but the oracle's address at its first
/// try, three tick arrays made, no reward, before any turn.
const SWAP: u32 = 19_900;
/// `swap_v2` over `swap`: a token program for each side, the mints read.
const SWAP_V2: u32 = 4_000;
/// The last turn where the price moves by an amount of token A.
const FROM_TOKEN_A: u32 = 4_800;
/// Each reward of the pool, counted forward to the clock once a swap: a
/// product and a division of 128 bits, whose cost is by its operands.
/// The most measured is 1,019, for a reward whose emissions a second,
/// a fixed point over 2⁶⁴, are a third of 2¹²⁸ (a third of 2⁶⁴ atoms a
/// second), counted two seconds on, at a liquidity of 2³²; one that emits
/// nothing costs 286 to 325.
const REWARD: u32 = 1_020;
/// Each reward again at each tick a swap crosses: the program carries
/// its growth across the tick. Measured at 9 to the unit.
const REWARD_CROSS: u32 = 9;
/// Around the derivation of a tick array's address.
const NO_ARRAY: u32 = 250;
/// A place of an array passed on the way to the next initialized tick.
const PLACE_FIXED: u32 = 15;
const PLACE_DYNAMIC: u32 = 38;
/// A turn toward a tick under zero, and one toward a tick from zero up
/// before its bits. Under zero a turn of one place is declared at 7,315:
/// the most a turn was measured to burn there is 7,311.5, at tick −327,600
/// and a liquidity of 3·10¹². Its cost moves with the liquidity and the
/// depth together, not with the set bits of the tick.
const TURN_UNDER_ZERO: u32 = 7_300;
const TURN_FROM_ZERO: u32 = 5_900;
/// A set bit of a tick from zero up, where its price is computed.
const BIT: u32 = 233;
/// A turn of a swap that pins its output, under one that pins its input,
/// on a pool without an oracle.
const TURN_PINNED_OUTPUT_LESS: u32 = 250;
/// Crossing a tick of a dynamic array, over one of a fixed array.
const CROSS_DYNAMIC: u32 = 900;
/// An oracle: read, moved by the clock and written; and each turn under
/// it, toward a tick under zero and toward one from zero up.
const ADAPTIVE: u32 = 6_000;
const ADAPTIVE_TURN_UNDER_ZERO: u32 = 1_400;
const ADAPTIVE_TURN_FROM_ZERO: u32 = 650;
/// A mint under Token-2022: its side of the swap, its first extension,
/// each one more.
const TOKEN_2022: u32 = 3_300;
const FIRST_EXTENSION: u32 = 1_500;
const EXTENSION: u32 = 550;
/// A mint that carries the transfer fee extension, charging or not; and
/// the second of two.
const TRANSFER_FEE: u32 = 17_000;
const TRANSFER_FEE_BOTH: u32 = 4_300;
/// A destination that requires a memo on what it receives.
const MEMO: u32 = 7_300;

/// What the program finds at the address of one of the three tick arrays
/// it asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArrayAt {
    /// An array the program made.
    Made,
    /// No account: the program derives the address to see that the
    /// instruction names it.
    Empty { bump: u8 },
    /// An array the instruction does not name: the program derives its
    /// address, finds it missing, and asks for no further one.
    NotNamed { bump: u8 },
}

/// What a mint under Token-2022 costs a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MintAt {
    /// How many extensions the mint has.
    pub extensions: u16,
    /// One of them is the transfer fee's.
    pub transfer_fee: bool,
}

/// The turns of a swap, as far as a leg knows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Turns {
    /// The turns the quote walked: how many are headed for a tick under
    /// zero, and how many for one from zero up.
    pub under_zero: u16,
    pub from_zero: u16,
    /// The set bits of the ticks from zero up whose prices the walk
    /// computes, each counted as often as it is priced.
    pub bits: u32,
    /// How many of the ticks the turns are headed for are in a dynamic
    /// array.
    pub dynamic: u16,
    /// The initialized ticks the turns are headed for: each is crossed
    /// once at most.
    pub crossed: u16,
    /// The places of fixed and of dynamic arrays passed on the way.
    pub places_fixed: u16,
    pub places_dynamic: u16,
}

/// The oracle of a pool with an adaptive fee, as far as a leg's compute
/// goes: the set bits of the ticks from zero up the program prices once a
/// swap, which are the two edges of the groups it walks one by one and
/// the size of a major swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AdaptiveAt {
    pub bits_once: u32,
}

/// What decides the burn of one swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Burn {
    pub form: Form,
    /// The last turn moves the price by an amount of token A: the input
    /// is pinned and is token A, or the output is and is token A.
    pub from_token_a: bool,
    /// The input is pinned; otherwise the output is.
    pub exact_in: bool,
    pub oracle_bump: u8,
    pub adaptive: Option<AdaptiveAt>,
    pub arrays: [Option<ArrayAt>; 3],
    pub turns: Turns,
    pub mint_in: Option<MintAt>,
    pub mint_out: Option<MintAt>,
    /// The account paid into requires a memo, or may.
    pub memo: bool,
    pub rewards: u8,
}

impl Turns {
    /// One turn more, toward `tick`, which is in a dynamic array or not.
    /// The tick's own bits are not counted here: how often its price is
    /// computed is the walk's to say.
    pub(crate) fn toward(&mut self, tick: i32, dynamic: bool) {
        if tick < 0 {
            self.under_zero = self.under_zero.saturating_add(1);
        } else {
            self.from_zero = self.from_zero.saturating_add(1);
        }
        self.dynamic = self.dynamic.saturating_add(u16::from(dynamic));
    }
}

/// The set bits of a tick whose price costs by them: none under zero.
pub(crate) fn bits(tick: i32) -> u32 {
    if tick > 0 {
        tick.count_ones()
    } else {
        0
    }
}

/// The multiples of a step between two ticks that are looked at one by
/// one for their bits; past that many the bound is of every tick between
/// the two.
const LOOKED_AT_MOST: i64 = 2_048;

/// **The most set bits of any tick from `low` to `high`**, counted as
/// [`bits`] counts them: under the highest bit the two differ at, `low`
/// has a zero where `high` has a one, and the tick with every bit set
/// under it is between them. Zero where there is no tick over zero.
pub(crate) fn most_bits(low: i32, high: i32) -> u32 {
    let low = low.max(1);
    if low > high {
        return 0;
    }
    if low == high {
        return bits(low);
    }
    // Both over zero: as unsigned they are themselves.
    let (low, high) = (low as u32, high as u32);
    let differ = 31 - (low ^ high).leading_zeros();
    let shared = (high >> differ >> 1).count_ones();
    (shared + differ).max(high.count_ones())
}

/// **The set bits of the `count` multiples of `step` from `low` to `high`
/// that have the most**, summed, or a number no smaller: where the
/// multiples are too many to look at, `count` times the most of any tick
/// between the two. What the prices of `count` different edges of groups
/// of ticks cost at most, wherever in the walk they are. Zero for a step
/// of zero.
pub(crate) fn most_bits_of(low: i32, high: i32, step: u16, count: u16) -> u32 {
    let low = low.max(1);
    if step == 0 || low > high || count == 0 {
        return 0;
    }
    let step = i64::from(step);
    let first = i64::from(low).div_euclid(step) * step;
    let first = if first < i64::from(low) {
        first + step
    } else {
        first
    };
    let multiples = (i64::from(high) - first).div_euclid(step) + 1;
    if multiples <= 0 {
        return 0;
    }
    if multiples > LOOKED_AT_MOST {
        return most_bits(low, high).saturating_mul(u32::from(count));
    }
    // How many multiples have each count of bits: a tick has 31 at most.
    let mut having = [0u16; 32];
    for n in 0..multiples {
        // Between two ticks of an i32: it is one.
        having[bits((first + n * step) as i32) as usize] += 1;
    }
    let (mut left, mut sum) = (u32::from(count), 0u32);
    for (set, many) in having.iter().enumerate().rev() {
        let taken = left.min(u32::from(*many));
        sum += taken * set as u32;
        left -= taken;
    }
    sum
}

/// The tries of a derivation that ends at `bump`, past the first.
fn tries_more(bump: u8) -> u32 {
    u32::from(u8::MAX - bump)
}

/// A count of extensions is a u16: the sum is far inside a u32.
fn mint(at: &MintAt) -> u32 {
    let extensions = u32::from(at.extensions);
    let mut units = TOKEN_2022;
    if extensions > 0 {
        units += FIRST_EXTENSION + EXTENSION * (extensions - 1);
    }
    if at.transfer_fee {
        units += TRANSFER_FEE;
    }
    units
}

/// **The units a swap is declared at.** Every product is of small
/// numbers: the sum stays far inside a u32, and saturates all the same.
pub(crate) fn units(burn: &Burn) -> u32 {
    let mut units = SWAP;
    if burn.form == Form::SwapV2 {
        units += SWAP_V2;
    }
    if burn.from_token_a {
        units += FROM_TOKEN_A;
    }
    // A bump is a byte and a pool has three rewards: far inside a u32.
    units += TRY * tries_more(burn.oracle_bump);
    units += REWARD * u32::from(burn.rewards);
    units = units.saturating_add(
        (REWARD_CROSS * u32::from(burn.rewards)).saturating_mul(u32::from(burn.turns.crossed)),
    );
    for array in burn.arrays.iter().flatten() {
        match array {
            ArrayAt::Made => {}
            ArrayAt::Empty { bump } | ArrayAt::NotNamed { bump } => {
                units += TRY * (tries_more(*bump) + 1) + NO_ARRAY;
            }
        }
    }
    for mint_at in [&burn.mint_in, &burn.mint_out].into_iter().flatten() {
        units = units.saturating_add(mint(mint_at));
    }
    if let (Some(a), Some(b)) = (&burn.mint_in, &burn.mint_out) {
        if a.transfer_fee && b.transfer_fee {
            units = units.saturating_add(TRANSFER_FEE_BOTH);
        }
    }
    if burn.memo {
        units = units.saturating_add(MEMO);
    }
    let turns = &burn.turns;
    let (under_zero, from_zero) = (u32::from(turns.under_zero), u32::from(turns.from_zero));
    let mut walk = TURN_UNDER_ZERO.saturating_mul(under_zero);
    walk = walk.saturating_add(TURN_FROM_ZERO.saturating_mul(from_zero));
    walk = walk.saturating_add(BIT.saturating_mul(turns.bits));
    walk = walk.saturating_add(CROSS_DYNAMIC.saturating_mul(u32::from(turns.dynamic)));
    walk = walk.saturating_add(PLACE_FIXED.saturating_mul(u32::from(turns.places_fixed)));
    walk = walk.saturating_add(PLACE_DYNAMIC.saturating_mul(u32::from(turns.places_dynamic)));
    match &burn.adaptive {
        Some(adaptive) => {
            units = units
                .saturating_add(ADAPTIVE)
                .saturating_add(BIT.saturating_mul(adaptive.bits_once));
            walk = walk.saturating_add(ADAPTIVE_TURN_UNDER_ZERO.saturating_mul(under_zero));
            walk = walk.saturating_add(ADAPTIVE_TURN_FROM_ZERO.saturating_mul(from_zero));
        }
        // Less than a turn costs: the sum stays over what the turns
        // took off it.
        None if !burn.exact_in => {
            walk -= TURN_PINNED_OUTPUT_LESS
                .saturating_mul(under_zero + from_zero)
                .min(walk);
        }
        None => {}
    }
    units.saturating_add(walk)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A swap of one turn toward a tick under zero, with nothing that
    /// adds to it.
    fn plain() -> Burn {
        Burn {
            form: Form::Swap,
            from_token_a: false,
            exact_in: true,
            oracle_bump: 255,
            adaptive: None,
            arrays: [Some(ArrayAt::Made); 3],
            turns: Turns {
                under_zero: 1,
                ..Turns::default()
            },
            mint_in: None,
            mint_out: None,
            memo: false,
            rewards: 0,
        }
    }

    /// Each part of the number, alone, over the plainest swap.
    #[test]
    fn each_part_adds_what_it_was_measured_at() {
        let base = units(&plain());
        assert_eq!(base, 19_900 + 7_300);
        let with = |change: &dyn Fn(&mut Burn)| {
            let mut burn = plain();
            change(&mut burn);
            units(&burn) as i64 - base as i64
        };
        assert_eq!(with(&|b| b.form = Form::SwapV2), 4_000);
        assert_eq!(with(&|b| b.from_token_a = true), 4_800);
        // The oracle's address: 1,500 for every try past the first.
        assert_eq!(with(&|b| b.oracle_bump = 254), 1_500);
        assert_eq!(with(&|b| b.oracle_bump = 250), 7_500);
        assert_eq!(with(&|b| b.oracle_bump = 0), 382_500);
        assert_eq!(with(&|b| b.rewards = 1), 1_020);
        assert_eq!(with(&|b| b.rewards = 3), 3_060);
        // A reward at each tick crossed.
        assert_eq!(with(&|b| b.turns.crossed = 40), 0);
        assert_eq!(
            with(&|b| {
                b.rewards = 3;
                b.turns.crossed = 40;
            }),
            3_060 + 3 * 9 * 40
        );
        // An address with no array: every try, the first included.
        assert_eq!(
            with(&|b| b.arrays[1] = Some(ArrayAt::Empty { bump: 255 })),
            1_750
        );
        assert_eq!(
            with(&|b| b.arrays[1] = Some(ArrayAt::Empty { bump: 253 })),
            4_750
        );
        assert_eq!(
            with(&|b| b.arrays[2] = Some(ArrayAt::NotNamed { bump: 255 })),
            1_750
        );
        assert_eq!(
            with(&|b| b.arrays[2] = Some(ArrayAt::NotNamed { bump: 254 })),
            3_250
        );
        assert_eq!(
            with(&|b| b.arrays = [Some(ArrayAt::Empty { bump: 254 }); 3]),
            9_750
        );
        // A place the instruction does not have costs nothing.
        assert_eq!(with(&|b| b.arrays[2] = None), 0);
        // The turns.
        assert_eq!(with(&|b| b.turns.under_zero = 4), 3 * 7_300);
        assert_eq!(with(&|b| b.turns.from_zero = 2), 2 * 5_900);
        assert_eq!(with(&|b| b.turns.bits = 11), 11 * 233);
        assert_eq!(with(&|b| b.turns.dynamic = 3), 2_700);
        assert_eq!(with(&|b| b.turns.places_fixed = 100), 1_500);
        assert_eq!(with(&|b| b.turns.places_dynamic = 100), 3_800);
        // A pinned output: 250 a turn less, on a pool without an oracle.
        assert_eq!(with(&|b| b.exact_in = false), -250);
        assert_eq!(
            with(&|b| {
                b.exact_in = false;
                b.turns.from_zero = 3;
            }),
            3 * 5_900 - 4 * 250
        );
        // An oracle: itself, the bits priced once, and each turn.
        let oracle = |bits_once| Some(AdaptiveAt { bits_once });
        assert_eq!(with(&|b| b.adaptive = oracle(0)), 6_000 + 1_400);
        assert_eq!(with(&|b| b.adaptive = oracle(9)), 6_000 + 1_400 + 9 * 233);
        assert_eq!(
            with(&|b| {
                b.adaptive = oracle(0);
                b.turns.from_zero = 2;
                b.exact_in = false;
            }),
            6_000 + 1_400 + 2 * (5_900 + 650)
        );
        // The mints.
        let mint = |extensions, transfer_fee| {
            Some(MintAt {
                extensions,
                transfer_fee,
            })
        };
        assert_eq!(with(&|b| b.mint_in = mint(0, false)), 3_300);
        assert_eq!(with(&|b| b.mint_out = mint(1, false)), 3_300 + 1_500);
        assert_eq!(
            with(&|b| b.mint_out = mint(8, false)),
            3_300 + 1_500 + 7 * 550
        );
        assert_eq!(with(&|b| b.mint_in = mint(1, true)), 3_300 + 1_500 + 17_000);
        assert_eq!(
            with(&|b| {
                b.mint_in = mint(1, true);
                b.mint_out = mint(3, true);
            }),
            2 * (3_300 + 1_500 + 17_000) + 2 * 550 + 4_300
        );
        assert_eq!(
            with(&|b| {
                b.mint_in = mint(1, true);
                b.mint_out = mint(1, false);
            }),
            2 * (3_300 + 1_500) + 17_000
        );
        assert_eq!(with(&|b| b.memo = true), 7_300);
    }

    /// The sum never wraps, whatever a caller says of the turns.
    #[test]
    fn the_sum_saturates() {
        let mut burn = plain();
        burn.turns = Turns {
            under_zero: u16::MAX,
            from_zero: u16::MAX,
            bits: u32::MAX,
            dynamic: u16::MAX,
            places_fixed: u16::MAX,
            places_dynamic: u16::MAX,
            crossed: u16::MAX,
        };
        burn.adaptive = Some(AdaptiveAt {
            bits_once: u32::MAX,
        });
        assert_eq!(units(&burn), u32::MAX);
        // A pinned output takes its 250 a turn off a walk that is at the
        // most a u32 holds, and no further.
        burn.exact_in = false;
        burn.adaptive = None;
        assert_eq!(units(&burn), 19_900 + (u32::MAX - 2 * 65_535 * 250));
        // No turn at all: the fixed parts.
        burn.turns = Turns::default();
        assert_eq!(units(&burn), 19_900);
    }

    /// A turn is counted under zero or from zero up by its tick, and its
    /// array's layout once.
    #[test]
    fn a_turn_is_counted_by_the_sign_of_its_tick() {
        let mut turns = Turns::default();
        turns.toward(-1, false);
        turns.toward(0, true);
        turns.toward(88, true);
        turns.toward(i32::MIN, false);
        assert_eq!(
            turns,
            Turns {
                under_zero: 2,
                from_zero: 2,
                dynamic: 2,
                ..Turns::default()
            }
        );
        assert_eq!(
            (bits(-7), bits(0), bits(1), bits(7), bits(443_636)),
            (0, 0, 1, 3, 10)
        );
    }

    fn most_by_hand(low: i32, high: i32) -> u32 {
        (low..=high).map(bits).max().unwrap_or(0)
    }

    /// The most bits of any tick between two is the one looked for tick
    /// by tick, over ranges at every scale.
    #[test]
    fn the_most_bits_between_two_ticks_are_found_without_looking_at_each() {
        for (low, high) in [
            (0, 0),
            (5, 5),
            (5, 4),
            (-9, -3),
            (-9, 0),
            (-9, 6),
            (1, 2),
            (7, 8),
            (8, 15),
            (16, 31),
            (17, 30),
            (1_000, 1_087),
            (20_064, 20_592),
            (65_535, 65_536),
            (65_536, 65_600),
            (131_000, 131_072),
            (262_143, 262_144),
            (400_000, 443_636),
        ] {
            assert_eq!(
                most_bits(low, high),
                most_by_hand(low, high),
                "{low}..={high}"
            );
        }
        let mut x = 0x9E37_79B9u32;
        for _ in 0..3_000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let low = (x % 500_000) as i32 - 30_000;
            let high = low + (x >> 20) as i32 % 3_000;
            assert_eq!(
                most_bits(low, high),
                most_by_hand(low, high),
                "{low}..={high}"
            );
        }
    }

    /// The bits of the edges of groups that have the most, summed, are
    /// the ones found by sorting every edge; and past what is looked at
    /// one by one, no fewer.
    #[test]
    fn the_edges_with_the_most_bits_are_summed() {
        let by_hand = |low: i32, high: i32, step: u16, count: u16| {
            let mut all: Vec<u32> = (low.max(1)..=high)
                .filter(|tick| tick % i32::from(step) == 0)
                .map(bits)
                .collect();
            all.sort_unstable_by(|a, b| b.cmp(a));
            all.iter().take(usize::from(count)).sum::<u32>()
        };
        for (low, high, step) in [
            (0, 0, 1u16),
            (1, 1, 1),
            (-500, 500, 64),
            (-500, -1, 64),
            (20_064, 20_592, 2),
            (20_064, 20_592, 16),
            (10_752, 13_312, 256),
            (80_000, 90_000, 96),
            (5, 3, 1),
            (100, 164, 64),
            (129, 191, 64),
        ] {
            for count in [0u16, 1, 2, 5, 40, 300, u16::MAX] {
                assert_eq!(
                    most_bits_of(low, high, step, count),
                    by_hand(low, high, step, count),
                    "{low}..={high} by {step}, {count}"
                );
            }
        }
        assert_eq!(most_bits_of(1, 1_000, 0, 5), 0);
        // More edges than are looked at: each counted at the most of any
        // tick between the two.
        let (low, high) = (1, 400_000);
        assert_eq!(LOOKED_AT_MOST, 2_048);
        assert_eq!(most_bits_of(low, high, 1, 3), 3 * most_bits(low, high));
        assert!(most_bits_of(low, high, 1, 3) >= by_hand(low, high, 1, 3));
        // Exactly as many as are looked at, and one more.
        assert_eq!(most_bits_of(1, 2_048, 1, 2), by_hand(1, 2_048, 1, 2));
        assert_eq!(most_bits_of(1, 2_049, 1, 2), 2 * most_bits(1, 2_049));
    }
}
