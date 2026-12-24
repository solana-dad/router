//! **The spot answer on states the recorded cases do not have, against the
//! venues' own programs**: written from a recorded case, or made by the
//! program itself.
//!
//! Raydium CLMM: limit orders as the next atom, at the pool's price and
//! after an empty range; a price resting on a tick with nothing in range;
//! every state of the dynamic fee; and orders reached by a jump across
//! groups of ticks. Meteora DAMM v2: inside the rate limiter's window; a
//! price at the end of its range; a constant product that tracks nothing
//! of a token. On each the module's quote is run by the program, the
//! answer is held to it, and where the module refuses the program
//! refuses or pays nothing.

use std::sync::Arc;

use dad_conformance::proof::{is_an_error_of, quote, recorded, request, swap};
use dad_conformance::spot::{at_spot, pools, refuses_more};
use dad_conformance::{Bench, Case};
use dad_num::U256;
use dad_venue::{Address, Mode, Pool, Quoted, Refusal, Venue, Walk};

/// The pool at `key`, opened from the bench as it is now.
fn reopen(venue: &dyn Venue, case: &Case, bench: &Bench, key: &Address) -> Arc<dyn Pool> {
    pools(venue, case, bench)
        .into_iter()
        .filter_map(Result::ok)
        .find(|pool| pool.key() == *key)
        .expect("the case's pool opens")
}

/// What the program did with `amount` of `input` sent for `min_out` at
/// least: what reached the trader and the bench after it, or its refusal.
fn run_at(
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    min_out: u64,
    steps: Option<u16>,
) -> Result<(u64, Bench), String> {
    let mut after = bench.clone();
    let mut req = request(&after, pool, input, amount, min_out, Mode::ExactIn);
    req.walk_steps = steps;
    let sent = swap(&mut after, pool, &req).map_err(|decline| format!("no leg: {decline}"))?;
    let ran = sent.ran()?;
    let delta = ran.outcome.token_delta(&ran.leg.destination);
    let received = u64::try_from(delta).map_err(|_| format!("the destination moved by {delta}"))?;
    Ok((received, after))
}

/// **A swap held to the spot answer on the program**: quoted no more than
/// the answer and short of it by `slack` at most; the program pays the
/// quote to the atom; asked for one atom more than the answer, the
/// program refuses with an error of its own.
fn held_small(
    what: &str,
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    slack: u128,
) -> (Quoted, u64, Bench) {
    let quoted = quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: {amount}: no quote: {refusal}"));
    let worth = at_spot(bench, pool, input, amount, Mode::ExactIn)
        .unwrap_or_else(|refusal| panic!("{what}: {amount}: no spot answer: {refusal}"));
    println!(
        "{what}: {amount} in: quoted {} (fee {}, {:?} turns), worth {worth}, short {} of {slack} allowed",
        quoted.amount,
        quoted.fee_amount,
        quoted.walk_steps,
        i128::from(worth) - i128::from(quoted.amount)
    );
    assert!(
        quoted.amount <= worth,
        "{what}: {amount} quoted {} over {worth}",
        quoted.amount
    );
    assert!(
        u128::from(worth - quoted.amount) <= slack,
        "{what}: {amount} quoted {} and worth {worth}: short past {slack}",
        quoted.amount
    );
    let (received, after) = run_at(bench, pool, input, amount, quoted.amount, quoted.walk_steps)
        .unwrap_or_else(|why| panic!("{what}: {amount} at its quote {}: {why}", quoted.amount));
    assert_eq!(received, quoted.amount, "{what}: {amount}: paid");
    let why = refuses_more(bench, pool, input, amount, worth + 1)
        .unwrap_or_else(|why| panic!("{what}: {amount} asked {}: {why}", worth + 1));
    assert!(is_an_error_of(&why, &pool.info().program), "{what}: {why}");
    (quoted, worth, after)
}

/// What the program does with a swap the module has no number for, sent
/// for nothing at least: its refusal, or what it paid.
fn sent_for_nothing(bench: &Bench, pool: &dyn Pool, input: &Address, amount: u64) -> String {
    match run_at(bench, pool, input, amount, 0, None) {
        Ok((received, _)) => format!("ran, paid {received}"),
        Err(why) => format!("refused: {why}"),
    }
}

fn wide_ceil(n: U256, d: U256) -> u128 {
    n.div_round(&d, true)
        .and_then(|q| q.try_u128())
        .unwrap_or(u128::MAX)
}

mod raydium_clmm {
    use dad_venue_raydium_clmm::accounts::{AmmConfig, PoolState};
    use dad_venue_raydium_clmm::price::Next;
    use dad_venue_raydium_clmm::tick::sqrt_price_at_tick;
    use dad_venue_raydium_clmm::{program, MODULE};

    use super::*;

    const Q64: u128 = 1 << 64;
    const ORDERS_ABOVE: i32 = 114_840;
    const ORDERS_FIRST_DOWN: i32 = 114_720;
    const POSITION_STARTS: i32 = 112_920;

    fn state(bench: &Bench, key: &Address) -> PoolState {
        PoolState::decode(&bench.account(key).unwrap().data).unwrap()
    }

    fn config_rate(bench: &Bench, state: &PoolState) -> u32 {
        AmmConfig::decode(&bench.account(&state.amm_config).unwrap().data)
            .unwrap()
            .trade_fee_rate
    }

    /// The array of `tick` and where the tick is in it.
    fn slot_of(key: &Address, state: &PoolState, tick: i32) -> (Address, usize) {
        let span = state.array_span();
        let start = tick.div_euclid(span) * span;
        let array = program::tick_array(key, start).unwrap();
        (
            array,
            44 + ((tick - start) / i32::from(state.tick_spacing)) as usize * 168,
        )
    }

    /// (net, gross, orders placed, orders partly filled and left)
    fn tick_of(bench: &Bench, key: &Address, tick: i32) -> (i128, u128, u64, u64) {
        let (array, at) = slot_of(key, &state(bench, key), tick);
        let data = bench.account(&array).unwrap().data;
        let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
        (
            i128::from_le_bytes(data[at + 4..at + 20].try_into().unwrap()),
            u128::from_le_bytes(data[at + 20..at + 36].try_into().unwrap()),
            word(at + 124),
            word(at + 132),
        )
    }

    fn write_liquidity(bench: &mut Bench, key: &Address, tick: i32, gross: u128, net: i128) {
        let (array, at) = slot_of(key, &state(bench, key), tick);
        let mut account = bench.account(&array).unwrap();
        account.data[at + 4..at + 20].copy_from_slice(&net.to_le_bytes());
        account.data[at + 20..at + 36].copy_from_slice(&gross.to_le_bytes());
        bench.svm.set_account(array, account).unwrap();
    }

    /// The price of token 0 in token 1 at a tick, in Q64.64, as the
    /// program rounds it for a fill.
    fn price_at(tick: i32, round_up: bool) -> u128 {
        let sqrt = sqrt_price_at_tick(tick).unwrap();
        let (hi, lo) = U256::mul(sqrt, sqrt).parts();
        let floor = (hi << 64) | (lo >> 64);
        if round_up && lo & (Q64 - 1) != 0 {
            floor + 1
        } else {
            floor
        }
    }

    /// What a range holds of the input at a price, and the atoms of a
    /// turn, as `tests/spot.rs` states them.
    fn depth(liquidity: u128, sqrt_price: u128, zero_for_one: bool) -> (u128, u128) {
        let square = U256::mul(sqrt_price, sqrt_price);
        let one = U256::from_parts(1, 0);
        if zero_for_one {
            (
                wide_ceil(U256::mul(liquidity, Q64), U256::from(sqrt_price)),
                wide_ceil(square, one) + liquidity.div_ceil(Q64) + 2,
            )
        } else {
            (
                U256::mul(liquidity, sqrt_price).shr(64).try_u128().unwrap(),
                wide_ceil(one, square) + wide_ceil(U256::mul(liquidity, Q64), square) + 2,
            )
        }
    }

    /// The whole number of millionths nearest to `fee` over `of`: the rate
    /// a turn charged, where `of` is large against a million.
    fn rate_of(fee: u64, of: u64) -> u32 {
        ((u128::from(fee) * 1_000_000 + u128::from(of) / 2) / u128::from(of)) as u32
    }

    fn describe(what: &str, bench: &Bench, key: &Address) {
        let st = state(bench, key);
        println!(
            "{what}: tick {} sqrt {} liquidity {} fee_on {:?} now {} config {} dynamic {:?}",
            st.tick_current,
            st.sqrt_price,
            st.liquidity,
            st.fee_on,
            bench.clock().unix_timestamp,
            config_rate(bench, &st),
            st.dynamic_fee
        );
    }

    /// **A price resting on a tick with orders, and orders as the next
    /// atom of an empty range, on the program.**
    #[test]
    fn orders_at_the_price_and_after_an_empty_range_on_the_program() {
        let (name, case, bench) = recorded("raydium-clmm-dynamic-fee").remove(0);
        let pool = pools(&MODULE, &case, &bench).remove(0).unwrap();
        let key = pool.key();
        let pair = pool.pair();
        let (base, quote_mint) = (pair.base.mint, pair.quote.mint);
        let recorded = state(&bench, &key);
        describe(&name, &bench, &key);
        for tick in [POSITION_STARTS, 113_280, ORDERS_FIRST_DOWN, ORDERS_ABOVE] {
            println!("tick {tick}: {:?}", tick_of(&bench, &key, tick));
        }
        assert_eq!(Some(recorded.sqrt_price), sqrt_price_at_tick(ORDERS_ABOVE));
        assert!(recorded.liquidity > 0 && recorded.tick_current == ORDERS_ABOVE - 1);

        // --- recorded: the price rests on a tick with orders, upward.
        let up = price_at(ORDERS_ABOVE, true);
        for amount in [100_026_144u64, 500_000_000, 834_090_618] {
            let (quoted, worth, _) = held_small(
                "recorded, up into the orders at the price",
                &bench,
                &*pool,
                &quote_mint,
                amount,
                3,
            );
            // Fee on the input (token 1): the rate the fill charged.
            let rate = rate_of(quoted.fee_amount, amount);
            let next = Next::Orders { price: up, rate };
            assert_eq!(
                next.at(amount, false, true),
                Some(worth),
                "{amount}: at the orders' price, rate {rate}"
            );
            println!("  the fill charged {rate} millionths; the answer is the orders' price at that rate");
        }
        // Downward from the tick: the range, at the tick's price.
        {
            let (held, atoms) = depth(recorded.liquidity, recorded.sqrt_price, true);
            let amount = u64::try_from(held / 1_000_000).unwrap();
            let slack = |worth: u64| u128::from(worth.div_ceil(1_000_000)) + atoms;
            let worth = at_spot(&bench, &*pool, &base, amount, Mode::ExactIn).unwrap();
            let (quoted, ..) = held_small(
                "recorded, down from the tick",
                &bench,
                &*pool,
                &base,
                amount,
                slack(worth),
            );
            println!("  turns {:?}", quoted.walk_steps);
        }

        // --- written: nothing in range, no position: orders alone.
        let mut written = bench.clone();
        let mut account = written.account(&key).unwrap();
        account.data[237..253].fill(0);
        written.svm.set_account(key, account).unwrap();
        for tick in [POSITION_STARTS, ORDERS_ABOVE] {
            write_liquidity(&mut written, &key, tick, 0, 0);
        }
        let emptied = reopen(&MODULE, &case, &written, &key);
        describe("emptied", &written, &key);
        let (_, _, placed, left) = tick_of(&written, &key, ORDERS_FIRST_DOWN);
        println!(
            "orders at {ORDERS_FIRST_DOWN}: {placed} placed, {left} left of the partly filled"
        );
        let down = price_at(ORDERS_FIRST_DOWN, false);
        let stored = Next::Range {
            sqrt_price: recorded.sqrt_price,
            rate: config_rate(&written, &recorded),
        };
        let mut partly = None;
        for amount in [1_000_000u64, 1_000_000_000, 100_000_000_000] {
            let (quoted, worth, after) = held_small(
                "emptied, down across the empty range into the orders",
                &written,
                &*emptied,
                &base,
                amount,
                3,
            );
            assert_eq!(quoted.walk_steps, Some(1), "the jump, and the fill on it");
            // Fee on the output (token 1): of what the orders gave up.
            let rate = rate_of(quoted.fee_amount, quoted.amount + quoted.fee_amount);
            let next = Next::Orders { price: down, rate };
            assert_eq!(
                next.at(amount, true, true),
                Some(worth),
                "{amount}: at the orders' price, rate {rate}"
            );
            let at_stored = stored.at(amount, true, true).unwrap();
            println!(
                "  the fill charged {rate} millionths; at the stored price and the config's rate the amount would be worth {at_stored} ({} ppm more)",
                (u128::from(at_stored - worth) * 1_000_000 / u128::from(worth))
            );
            assert!(at_stored > worth);
            partly = Some(after);
        }
        // Upward on the emptied pool: the orders at the price itself.
        for amount in [100_026_144u64, 834_090_618] {
            let (quoted, worth, _) = held_small(
                "emptied, up into the orders at the price",
                &written,
                &*emptied,
                &quote_mint,
                amount,
                3,
            );
            let rate = rate_of(quoted.fee_amount, amount);
            assert_eq!(
                Next::Orders { price: up, rate }.at(amount, false, true),
                Some(worth)
            );
        }
        // --- the program's own state after a fill in part: the price
        // rests on the tick whose orders are partly filled.
        let partly = partly.unwrap();
        let pool_then = reopen(&MODULE, &case, &partly, &key);
        describe("after a fill in part", &partly, &key);
        println!(
            "tick {ORDERS_FIRST_DOWN}: {:?}",
            tick_of(&partly, &key, ORDERS_FIRST_DOWN)
        );
        let then = state(&partly, &key);
        assert_eq!(Some(then.sqrt_price), sqrt_price_at_tick(ORDERS_FIRST_DOWN));
        assert_eq!(then.liquidity, 0);
        let (quoted, worth, _) = held_small(
            "partly filled, down into the rest of the orders at the price",
            &partly,
            &*pool_then,
            &base,
            1_000_000_000,
            3,
        );
        let rate = rate_of(quoted.fee_amount, quoted.amount + quoted.fee_amount);
        assert_eq!(
            Next::Orders { price: down, rate }.at(1_000_000_000, true, true),
            Some(worth)
        );
        // Upward from there: an empty range of 120 ticks, then the
        // orders at the tick above.
        for amount in [100_026_144u64, 700_000_000] {
            let (quoted, worth, _) = held_small(
                "partly filled, up across the empty range into the orders above",
                &partly,
                &*pool_then,
                &quote_mint,
                amount,
                3,
            );
            let rate = rate_of(quoted.fee_amount, amount);
            assert_eq!(
                Next::Orders { price: up, rate }.at(amount, false, true),
                Some(worth),
                "rate {rate}"
            );
            println!("  the fill charged {rate} millionths");
        }
    }

    /// **The program's own empty range**: the orders above the price
    /// bought whole leave the pool on the tick with nothing in range.
    /// Upward nothing trades; downward the tick is crossed with nothing
    /// traded and the next atom trades in the position, at the tick's
    /// price.
    #[test]
    fn a_price_resting_on_a_tick_with_nothing_in_range_on_the_program() {
        let (name, case, bench) = recorded("raydium-clmm-dynamic-fee").remove(0);
        let pool = pools(&MODULE, &case, &bench).remove(0).unwrap();
        let key = pool.key();
        let pair = pool.pair();
        let (base, quote_mint) = (pair.base.mint, pair.quote.mint);
        let recorded = state(&bench, &key);
        let most = 834_191_757u64;
        let quoted = quote(
            &bench,
            &*pool,
            &quote_mint,
            most,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        let (received, after) = run_at(
            &bench,
            &*pool,
            &quote_mint,
            most,
            quoted.amount,
            quoted.walk_steps,
        )
        .unwrap();
        assert_eq!(received, 8_247);
        let then = state(&after, &key);
        describe(&format!("{name}, the orders bought whole"), &after, &key);
        assert_eq!((then.liquidity, then.tick_current), (0, ORDERS_ABOVE));
        assert_eq!(Some(then.sqrt_price), sqrt_price_at_tick(ORDERS_ABOVE));
        let pool_then = reopen(&MODULE, &case, &after, &key);
        // Upward: nothing, for both, and for the program.
        for amount in [1u64, 1_000, 1_000_000_000] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                assert_eq!(
                    at_spot(&after, &*pool_then, &quote_mint, amount, mode),
                    Err(Refusal::NoDepth)
                );
            }
            assert_eq!(
                quote(
                    &after,
                    &*pool_then,
                    &quote_mint,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                Err(Refusal::NoDepth)
            );
            println!(
                "up from the tick, nothing above: {amount}: the program {}",
                sent_for_nothing(&after, &*pool_then, &quote_mint, amount)
            );
        }
        // Downward: across the tick, then the range.
        for wait in [0u32, 30, 4_000] {
            let mut later = after.clone();
            later.advance(wait);
            let pool_later = reopen(&MODULE, &case, &later, &key);
            let edge = sqrt_price_at_tick(ORDERS_ABOVE).unwrap();
            let (held, atoms) = depth(recorded.liquidity, edge, true);
            for part in [1_000_000u128, 10_000] {
                let amount = u64::try_from(held / part).unwrap();
                let worth = at_spot(&later, &*pool_later, &base, amount, Mode::ExactIn).unwrap();
                let slack = u128::from(worth).div_ceil(part) + atoms;
                let (quoted, worth, _) = held_small(
                    &format!("{wait} s on, down across the tick into the range"),
                    &later,
                    &*pool_later,
                    &base,
                    amount,
                    slack,
                );
                if part == 1_000_000 {
                    assert_eq!(quoted.walk_steps, Some(2), "the tick, and the trade");
                }
                // Fee on the output: the rate of the turn that traded.
                let rate = rate_of(quoted.fee_amount, quoted.amount + quoted.fee_amount);
                if part == 1_000_000 {
                    assert_eq!(
                        Next::Range {
                            sqrt_price: edge,
                            rate
                        }
                        .at(amount, true, true),
                        Some(worth),
                        "at the tick's price, rate {rate}"
                    );
                }
                println!("  the turn charged {rate} millionths");
            }
        }
    }

    /// **The dynamic fee at its reference, away from it, decaying and at
    /// its cap**: a small swap each way is paid the answer by the
    /// program, after the program's own swaps and waits.
    #[test]
    fn a_small_swap_is_paid_the_answer_at_every_state_of_the_dynamic_fee() {
        let (name, case, bench) = recorded("raydium-clmm-dynamic-fee").remove(0);
        let pool = pools(&MODULE, &case, &bench).remove(0).unwrap();
        let key = pool.key();
        let pair = pool.pair();
        let (base, quote_mint) = (pair.base.mint, pair.quote.mint);
        let fee = state(&bench, &key).dynamic_fee.unwrap();
        let mut held_swaps = 0;
        let mut rates = Vec::new();
        // Two sales, as the proof in `tests/spot.rs` makes them; then a larger one
        // and a swap back an hour later, which leaves the accumulator at
        // its maximum (the bench's own proof of the quote says so).
        let mut walked = bench.clone();
        for sold in [6_000_000_000_000u64, 12_000_000_000_000] {
            let pool = reopen(&MODULE, &case, &walked, &key);
            let quoted = quote(&walked, &*pool, &base, sold, Mode::ExactIn, Walk::WIDEST).unwrap();
            walked = run_at(
                &walked,
                &*pool,
                &base,
                sold,
                quoted.amount,
                quoted.walk_steps,
            )
            .unwrap()
            .1;
        }
        let mut capped = bench.clone();
        for (input, amount, wait) in [
            (base, 58_538_705_142_183u64, 3_600u32),
            (quote_mint, 4_314_331_576_210_100_223, 10),
        ] {
            let pool = reopen(&MODULE, &case, &capped, &key);
            let quoted =
                quote(&capped, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
            capped = run_at(
                &capped,
                &*pool,
                &input,
                amount,
                quoted.amount,
                quoted.walk_steps,
            )
            .unwrap()
            .1;
            capped.advance(wait);
        }
        let at_cap = state(&capped, &key).dynamic_fee.unwrap();
        assert_eq!(
            at_cap.volatility_accumulator,
            at_cap.max_volatility_accumulator
        );
        let waits = [
            0u32,
            5,
            u32::from(fee.filter_period) - 1,
            u32::from(fee.filter_period),
            u32::from(fee.decay_period) - 1,
            u32::from(fee.decay_period),
            u32::from(fee.decay_period) + 1_000,
        ];
        for (label, from) in [("after two sales", &walked), ("at the cap", &capped)] {
            for wait in waits {
                let mut later = from.clone();
                later.advance(wait);
                let pool = reopen(&MODULE, &case, &later, &key);
                let st = state(&later, &key);
                assert!(st.liquidity > 0);
                for (input, zero_for_one) in [(base, true), (quote_mint, false)] {
                    let (held, atoms) = depth(st.liquidity, st.sqrt_price, zero_for_one);
                    let amount = u64::try_from(held / 1_000_000).unwrap();
                    let worth = at_spot(&later, &*pool, &input, amount, Mode::ExactIn).unwrap();
                    let slack = u128::from(worth.div_ceil(1_000_000)) + atoms;
                    let (quoted, worth, _) = held_small(
                        &format!("{name}: {label}, {wait} s on, zero_for_one {zero_for_one}"),
                        &later,
                        &*pool,
                        &input,
                        amount,
                        slack,
                    );
                    // The pool takes its fee in token 1.
                    let rate = if zero_for_one {
                        rate_of(quoted.fee_amount, quoted.amount + quoted.fee_amount)
                    } else {
                        rate_of(quoted.fee_amount, amount)
                    };
                    if quoted.walk_steps == Some(1) {
                        assert_eq!(
                            Next::Range {
                                sqrt_price: st.sqrt_price,
                                rate
                            }
                            .at(amount, zero_for_one, true),
                            Some(worth),
                            "{label} {wait} {zero_for_one}: rate {rate}"
                        );
                    }
                    rates.push((label, wait, zero_for_one, rate, quoted.walk_steps));
                    held_swaps += 1;
                }
            }
        }
        println!("rates charged: {rates:?}");
        println!("config {}", config_rate(&bench, &state(&bench, &key)));
        assert_eq!(held_swaps, 28);
    }

    /// **Orders reached by a jump across groups of ticks, under a
    /// dynamic fee that is not nothing**: after the program's own two
    /// sales the fee's reference is groups away; the range is then
    /// written empty, and the next atom each way is a tick's orders, a
    /// jump of several groups away. The program charges the fill the
    /// rate of the group the jump starts in, not of the group it lands
    /// in, and the answer is the orders' price at that rate.
    #[test]
    fn orders_after_a_jump_across_groups_are_charged_the_rate_the_jump_starts_at() {
        let (name, case, bench) = recorded("raydium-clmm-dynamic-fee").remove(0);
        let pool = pools(&MODULE, &case, &bench).remove(0).unwrap();
        let key = pool.key();
        let pair = pool.pair();
        let (base, quote_mint) = (pair.base.mint, pair.quote.mint);
        let mut walked = bench.clone();
        for sold in [6_000_000_000_000u64, 12_000_000_000_000] {
            let pool = reopen(&MODULE, &case, &walked, &key);
            let quoted = quote(&walked, &*pool, &base, sold, Mode::ExactIn, Walk::WIDEST).unwrap();
            walked = run_at(
                &walked,
                &*pool,
                &base,
                sold,
                quoted.amount,
                quoted.walk_steps,
            )
            .unwrap()
            .1;
        }
        describe(&format!("{name}, after two sales"), &walked, &key);
        let known = [POSITION_STARTS, 113_280, ORDERS_FIRST_DOWN, ORDERS_ABOVE];
        for tick in known {
            println!("tick {tick}: {:?}", tick_of(&walked, &key, tick));
        }
        // Nothing in range, no position.
        let mut account = walked.account(&key).unwrap();
        account.data[237..253].fill(0);
        walked.svm.set_account(key, account).unwrap();
        for tick in [POSITION_STARTS, ORDERS_ABOVE] {
            write_liquidity(&mut walked, &key, tick, 0, 0);
        }
        let config = config_rate(&walked, &state(&walked, &key));
        let mut seen = Vec::new();
        for wait in [5u32, 200, 4_000] {
            let mut later = walked.clone();
            later.advance(wait);
            let pool = reopen(&MODULE, &case, &later, &key);
            let st = state(&later, &key);
            let fee = st.dynamic_fee.unwrap();
            let spacing = i32::from(st.tick_spacing);
            let now = later.clock().unix_timestamp as u64;
            // The references as a swap moves them when it starts.
            let elapsed = now - fee.last_update_timestamp;
            let start_group = st.tick_current.div_euclid(spacing);
            let (reference, volatility_reference) = if elapsed < u64::from(fee.filter_period) {
                (fee.tick_spacing_index_reference, fee.volatility_reference)
            } else if elapsed < u64::from(fee.decay_period) {
                (
                    start_group,
                    (u64::from(fee.volatility_accumulator) * u64::from(fee.reduction_factor)
                        / 10_000) as u32,
                )
            } else {
                (start_group, 0)
            };
            let rate_at = |group: i32| {
                let accumulator = (u64::from(volatility_reference)
                    + u64::from((reference - group).unsigned_abs()) * 10_000)
                    .min(u64::from(fee.max_volatility_accumulator));
                let crossed = u128::from(accumulator) * u128::from(st.tick_spacing);
                let dynamic = (u128::from(fee.dynamic_fee_control) * crossed * crossed)
                    .div_ceil(10_000_000_000_000);
                (u128::from(config) + dynamic).min(100_000) as u32
            };
            for (input, zero_for_one) in [(base, true), (quote_mint, false)] {
                // The first tick that way with orders left, of the
                // sixty of the pool's one array.
                let (array, _) = slot_of(&key, &st, st.tick_current);
                let data = later.account(&array).unwrap().data;
                let first = i32::from_le_bytes(data[40..44].try_into().unwrap());
                let with_orders: Vec<i32> = (0..60)
                    .map(|i| first + i * spacing)
                    .filter(|tick| {
                        let (_, _, placed, left) = tick_of(&later, &key, *tick);
                        placed + left > 0
                    })
                    .collect();
                let target = if zero_for_one {
                    with_orders
                        .iter()
                        .rev()
                        .copied()
                        .find(|tick| *tick <= st.tick_current)
                } else {
                    with_orders
                        .iter()
                        .copied()
                        .find(|tick| *tick > st.tick_current)
                };
                if wait == 5 && zero_for_one {
                    println!("ticks with orders: {with_orders:?}");
                }
                let Some(target) = target else {
                    println!("{wait} s on, zero_for_one {zero_for_one}: no orders that way");
                    continue;
                };
                // The group a turn that ends on the tick is in.
                let mut landing = target.div_euclid(spacing);
                if !zero_for_one && target % spacing == 0 {
                    landing -= 1;
                }
                let price = price_at(target, !zero_for_one);
                let amounts: [u64; 2] = if zero_for_one {
                    [1_000_000, 500_000_000]
                } else {
                    [100_026_144, 700_000_000]
                };
                for amount in amounts {
                    let (quoted, worth, _) = held_small(
                        &format!("{wait} s on, zero_for_one {zero_for_one}, a jump from tick {} (group {start_group}) to the orders at {target} (group {landing}), reference {reference}", st.tick_current),
                        &later,
                        &*pool,
                        &input,
                        amount,
                        3,
                    );
                    assert_eq!(quoted.walk_steps, Some(1));
                    let charged = if zero_for_one {
                        rate_of(quoted.fee_amount, quoted.amount + quoted.fee_amount)
                    } else {
                        rate_of(quoted.fee_amount, amount)
                    };
                    println!(
                        "  the program charged {charged}; the group it starts in is at {}, the group it lands in at {}",
                        rate_at(start_group),
                        rate_at(landing)
                    );
                    assert_eq!(
                        Next::Orders {
                            price,
                            rate: charged
                        }
                        .at(amount, zero_for_one, true),
                        Some(worth),
                        "the answer is the orders' price at the rate the program charged"
                    );
                    seen.push((
                        wait,
                        zero_for_one,
                        charged,
                        rate_at(start_group),
                        rate_at(landing),
                    ));
                }
            }
        }
        println!("the seconds waited, the way, the rate charged, the rate of the group the jump starts in and of the one it lands in: {seen:?}");
        assert!(
            seen.iter()
                .any(|(_, _, _, start, landing)| start != landing),
            "a jump that tells the two apart"
        );
        for (_, _, charged, start, _) in &seen {
            assert_eq!(charged, start);
        }
    }
}

mod meteora_damm_v2 {
    use dad_venue_meteora_damm_v2::accounts::PoolState;
    use dad_venue_meteora_damm_v2::price::Curve;
    use dad_venue_meteora_damm_v2::{DammV2Pool, MODULE};

    use super::*;

    const TRACKED_A_AT: usize = 680;
    const TRACKED_B_AT: usize = 688;

    fn the_case(name: &str) -> (String, Case, Bench, Address) {
        let (name, case, bench) = recorded(name).remove(0);
        let key = pools(&MODULE, &case, &bench).remove(0).unwrap().key();
        (name, case, bench, key)
    }

    fn state(bench: &Bench, key: &Address) -> PoolState {
        PoolState::decode(&bench.account(key).unwrap().data).unwrap()
    }

    fn write(bench: &mut Bench, key: &Address, at: usize, bytes: &[u8]) {
        let mut account = bench.account(key).unwrap();
        account.data[at..at + bytes.len()].copy_from_slice(bytes);
        bench.svm.set_account(*key, account).unwrap();
    }

    /// What the pool holds of the input at its price, and the atoms one
    /// swap can take of its output, as `tests/spot.rs` states them
    /// (no mint that withholds here).
    fn depth(bench: &Bench, key: &Address, a_to_b: bool) -> (u128, u128) {
        let typed = DammV2Pool::at(*key, &bench.chain()).unwrap();
        let (held, atom, unit) = match typed.tracked_reserves().unwrap().curve {
            Curve::Concentrated {
                sqrt_price,
                liquidity,
                ..
            } => {
                let square = U256::mul(sqrt_price, sqrt_price);
                let one = U256::from_parts(1, 0);
                if a_to_b {
                    (liquidity / sqrt_price, wide_ceil(square, one), 1)
                } else {
                    (
                        U256::mul(liquidity, sqrt_price).parts().0,
                        wide_ceil(one, square),
                        wide_ceil(U256::from(liquidity), square),
                    )
                }
            }
            Curve::Compounding { a, b } => {
                let (reserve_in, reserve_out) = if a_to_b { (a, b) } else { (b, a) };
                (
                    reserve_in.into(),
                    u128::from(reserve_out).div_ceil(u128::from(reserve_in.max(1))),
                    0,
                )
            }
        };
        (held, atom + unit + 2)
    }

    /// A millionth of the pool, each way it is given, held to the answer
    /// on the program. How many ran.
    fn small_each(what: &str, case: &Case, bench: &Bench, key: &Address, ways: &[bool]) -> u32 {
        let pool = reopen(&MODULE, case, bench, key);
        let pair = pool.pair();
        let mut ran = 0;
        for a_to_b in ways {
            let input = if *a_to_b {
                pair.base.mint
            } else {
                pair.quote.mint
            };
            let (held, atoms) = depth(bench, key, *a_to_b);
            let Some(amount) = u64::try_from(held / 1_000_000).ok().filter(|a| *a >= 1_000) else {
                println!("{what}: a_to_b {a_to_b}: too shallow");
                continue;
            };
            let worth = at_spot(bench, &*pool, &input, amount, Mode::ExactIn)
                .unwrap_or_else(|r| panic!("{what}: a_to_b {a_to_b}: {r}"));
            if let Err(refusal) = quote(bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            {
                println!("{what}: a_to_b {a_to_b}: {amount} is worth {worth} and has no quote ({refusal}): too shallow");
                continue;
            }
            let slack = u128::from(worth.div_ceil(1_000_000)) + atoms;
            held_small(
                &format!("{what}: a_to_b {a_to_b}"),
                bench,
                &*pool,
                &input,
                amount,
                slack,
            );
            ran += 1;
        }
        ran
    }

    /// **Inside the rate limiter's window, on the program**: both ways are
    /// paid the answer at the base fee, in its first second, in its last
    /// and a second past it; and each amount, exact in and exact out, has
    /// the answer and the quote it has past the window.
    #[test]
    fn inside_the_rate_limiters_window_on_the_program() {
        let (name, case, fresh, key) = the_case("meteora-damm-v2-rate-limiter");
        let on_chain = state(&fresh, &key);
        assert_eq!(on_chain.base_fee.mode, 2);
        let (duration, _) = on_chain.base_fee.second_factor_halves();
        let now = fresh.clock().unix_timestamp as u64;
        assert_eq!(on_chain.activation_type, 1);
        println!(
            "{name}: duration {duration}, base fee {:?}",
            on_chain.base_fee
        );
        assert_eq!(
            small_each("as recorded", &case, &fresh, &key, &[true, false]),
            2
        );
        let mut inside = fresh;
        write(&mut inside, &key, 472, &now.to_le_bytes());
        let mut last = inside.clone();
        last.advance(duration);
        let mut after = inside.clone();
        after.advance(duration + 1);
        let past = reopen(&MODULE, &case, &after, &key);
        for (label, bench) in [("the window's first second", &inside), ("its last", &last)] {
            let pool = reopen(&MODULE, &case, bench, &key);
            let pair = pool.pair();
            for input in [pair.base.mint, pair.quote.mint] {
                for amount in [1u64, 1_000_000, 1_000_000_000, u64::MAX] {
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        let asked = |pool: &dyn Pool, bench: &Bench| {
                            (
                                at_spot(bench, pool, &input, amount, mode),
                                quote(bench, pool, &input, amount, mode, Walk::WIDEST),
                            )
                        };
                        assert_eq!(
                            asked(&*pool, bench),
                            asked(&*past, &after),
                            "{label}: {amount} of {input}, {mode:?}"
                        );
                    }
                }
            }
            assert_eq!(small_each(label, &case, bench, &key, &[true, false]), 2);
        }
        assert_eq!(
            small_each(
                "a second past the window",
                &case,
                &after,
                &key,
                &[true, false]
            ),
            2
        );
    }

    /// **A price at the end of its range, on the program**: the way that
    /// would leave the range has no answer and no quote, and the program
    /// refuses the swap or pays nothing for it; the way back in is paid
    /// the answer.
    #[test]
    fn a_price_at_the_end_of_its_range_on_the_program() {
        for case_name in [
            "meteora-damm-v2-only-b",
            "meteora-damm-v2-both-token",
            "meteora-damm-v2-dynamic-fee",
        ] {
            let (name, case, fresh, key) = the_case(case_name);
            let on_chain = state(&fresh, &key);
            println!(
                "{name}: sqrt {} in [{}, {}], liquidity {}, tracked a {} b {}, layout {}",
                on_chain.sqrt_price,
                on_chain.sqrt_min_price,
                on_chain.sqrt_max_price,
                on_chain.liquidity,
                on_chain.token_a_amount,
                on_chain.token_b_amount,
                on_chain.layout_version
            );
            for (end, at, leaves_a_to_b) in [
                ("the lower end", on_chain.sqrt_min_price, true),
                ("the upper end", on_chain.sqrt_max_price, false),
            ] {
                let mut bench = fresh.clone();
                write(&mut bench, &key, 456, &at.to_le_bytes());
                if on_chain.dynamic_fee.is_some() {
                    // The reference of the dynamic fee with the price.
                    write(&mut bench, &key, 104, &at.to_le_bytes());
                }
                let pool = reopen(&MODULE, &case, &bench, &key);
                let pair = pool.pair();
                let (out_of, into) = if leaves_a_to_b {
                    (pair.base.mint, pair.quote.mint)
                } else {
                    (pair.quote.mint, pair.base.mint)
                };
                let mut program_said = Vec::new();
                for amount in [1u64, 1_000, 1_000_000, 1_000_000_000_000] {
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        assert_eq!(
                            at_spot(&bench, &*pool, &out_of, amount, mode),
                            Err(Refusal::NoDepth),
                            "{name}, {end}: {amount} {mode:?}"
                        );
                        let quoted = quote(&bench, &*pool, &out_of, amount, mode, Walk::WIDEST);
                        assert_eq!(
                            quoted.err(),
                            Some(Refusal::NoDepth),
                            "{name}, {end}: {amount} {mode:?}"
                        );
                    }
                    program_said.push((amount, sent_for_nothing(&bench, &*pool, &out_of, amount)));
                }
                println!("{name}, at {end}, the way out: {program_said:?}");
                for (_, said) in &program_said {
                    assert!(
                        said == "ran, paid 0" || said.starts_with("refused"),
                        "{name}, {end}: {said}"
                    );
                }
                // The way back in.
                let a_to_b = !leaves_a_to_b;
                let (held, atoms) = depth(&bench, &key, a_to_b);
                let amount = u64::try_from(held / 1_000_000).unwrap_or(u64::MAX);
                match at_spot(&bench, &*pool, &into, amount.max(1), Mode::ExactIn) {
                    Ok(worth) if amount >= 1_000 => {
                        let quotes =
                            quote(&bench, &*pool, &into, amount, Mode::ExactIn, Walk::WIDEST);
                        if quotes.is_ok() {
                            let slack = u128::from(worth.div_ceil(1_000_000)) + atoms;
                            held_small(
                                &format!("{name}, from {end}, a_to_b {a_to_b}"),
                                &bench,
                                &*pool,
                                &into,
                                amount,
                                slack,
                            );
                        } else {
                            println!("{name}, from {end}: worth {worth}, and no quote of {amount}: {quotes:?}; the program {}", sent_for_nothing(&bench, &*pool, &into, amount));
                        }
                    }
                    other => println!("{name}, from {end}: {amount}: {other:?}"),
                }
            }
        }
    }

    /// **A constant product that tracks nothing of a token, on the
    /// program**, each token and each way.
    #[test]
    fn a_constant_product_that_tracks_nothing_of_a_token_on_the_program() {
        for case_name in [
            "meteora-damm-v2-compounding",
            "meteora-damm-v2-compounding-dynamic",
        ] {
            let (name, case, fresh, key) = the_case(case_name);
            let on_chain = state(&fresh, &key);
            println!(
                "{name}: tracked a {} b {}, sqrt {}, dynamic {:?}",
                on_chain.token_a_amount,
                on_chain.token_b_amount,
                on_chain.sqrt_price,
                on_chain.dynamic_fee
            );
            for (nothing_of, at) in [("a", TRACKED_A_AT), ("b", TRACKED_B_AT)] {
                let mut bench = fresh.clone();
                write(&mut bench, &key, at, &0u64.to_le_bytes());
                let pool = reopen(&MODULE, &case, &bench, &key);
                let pair = pool.pair();
                for (way, input) in [("a in", pair.base.mint), ("b in", pair.quote.mint)] {
                    for amount in [1u64, 1_000, 1_000_000_000] {
                        let spot_in = at_spot(&bench, &*pool, &input, amount, Mode::ExactIn);
                        let spot_out = at_spot(&bench, &*pool, &input, amount, Mode::ExactOut);
                        let quoted =
                            quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                                .map(|quoted| quoted.amount);
                        let program = match &quoted {
                            Ok(quoted) => {
                                match run_at(&bench, &*pool, &input, amount, *quoted, None) {
                                    Ok((received, _)) => {
                                        format!("ran at the quote, paid {received}")
                                    }
                                    Err(why) => format!("refused at the quote: {why}"),
                                }
                            }
                            Err(_) => sent_for_nothing(&bench, &*pool, &input, amount),
                        };
                        println!(
                            "{name}, nothing of {nothing_of}, {way}, {amount}: spot in {spot_in:?} out {spot_out:?}, quote {quoted:?}, the program {program}"
                        );
                        // No answer: the program pays nothing, or
                        // refuses.
                        match spot_in {
                            Err(refusal) => {
                                assert_eq!(refusal, Refusal::NoDepth);
                                assert_eq!(spot_out, Err(Refusal::NoDepth));
                                assert!(
                                    program == "ran, paid 0" || program.starts_with("refused"),
                                    "{program}"
                                );
                            }
                            // An answer: the program pays no more.
                            Ok(worth) => {
                                if let Ok(quoted) = quoted {
                                    assert!(quoted <= worth);
                                    assert_eq!(program, format!("ran at the quote, paid {quoted}"));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// **A price at the end of its range, the range written to end at
    /// the pool's price**: the way out has no answer, no quote, and the
    /// program refuses it or pays nothing; the way in is paid the answer.
    #[test]
    fn a_range_written_to_end_at_the_price_on_the_program() {
        let mut ran = 0;
        for case_name in [
            "meteora-damm-v2-only-b",
            "meteora-damm-v2-both-token",
            "meteora-damm-v2-dynamic-fee",
            "meteora-damm-v2-price-schedule",
            "meteora-damm-v2-transfer-fee",
        ] {
            let (name, case, fresh, key) = the_case(case_name);
            let on_chain = state(&fresh, &key);
            for (end, at, leaves_a_to_b) in [
                ("the lower end", 424usize, true),
                ("the upper end", 440, false),
            ] {
                let mut bench = fresh.clone();
                write(&mut bench, &key, at, &on_chain.sqrt_price.to_le_bytes());
                let pool = reopen(&MODULE, &case, &bench, &key);
                let pair = pool.pair();
                let out_of = if leaves_a_to_b {
                    pair.base.mint
                } else {
                    pair.quote.mint
                };
                let mut program_said = Vec::new();
                for amount in [1u64, 1_000, 1_000_000, 1_000_000_000_000] {
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        assert_eq!(
                            at_spot(&bench, &*pool, &out_of, amount, mode),
                            Err(Refusal::NoDepth),
                            "{name}, {end}: {amount} {mode:?}"
                        );
                        let quoted = quote(&bench, &*pool, &out_of, amount, mode, Walk::WIDEST);
                        assert_eq!(
                            quoted.err(),
                            Some(Refusal::NoDepth),
                            "{name}, {end}: {amount} {mode:?}"
                        );
                    }
                    let said = sent_for_nothing(&bench, &*pool, &out_of, amount);
                    assert!(
                        said == "ran, paid 0" || said.starts_with("refused"),
                        "{name}, {end}: {said}"
                    );
                    program_said.push((amount, said.chars().take(60).collect::<String>()));
                }
                println!(
                    "{name}, the range ends at the price, {end}, the way out: {program_said:?}"
                );
                if case_name == "meteora-damm-v2-transfer-fee" {
                    // The way in crosses a mint that withholds: the
                    // answer is there, and the bound is the one `tests/spot.rs` holds.
                    let input = if leaves_a_to_b {
                        pair.quote.mint
                    } else {
                        pair.base.mint
                    };
                    println!(
                        "{name}, from {end}: {:?}",
                        at_spot(&bench, &*pool, &input, 1_000_000, Mode::ExactIn)
                    );
                    continue;
                }
                ran += small_each(
                    &format!("{name}, from {end}"),
                    &case,
                    &bench,
                    &key,
                    &[!leaves_a_to_b],
                );
            }
        }
        println!("{ran} swaps back into the range ran");
        assert!(ran >= 4, "{ran}");
    }
}
