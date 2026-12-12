//! Hostile instrument and book bytes: the quote refuses them, it never
//! panics and never walks a book for ever. Every arithmetic on account data
//! is checked, so a market written to take the router down is a market the
//! router does not price.

use dad_venue_deriverse::accounts::{
    State, ASK_BEGIN, ASK_COUNT, ASSET_TOKENS, BEST_ASK, BEST_BID, BID_BEGIN, BID_COUNT,
    BOOK_HEADER, CRNCY_TOKENS, DAY_VOL, DEC_FACTOR, FIXED_FEE, LAST_PX, LINE, MASK, NULL, ORDER,
    SPOT_FEE,
};
use dad_venue_deriverse::price::{at_rate, exact_in};

const INSTR: &[u8] = include_bytes!("data/instr.bin");
const LINES: &[u8] = include_bytes!("data/lines.bin");
const BIDS: &[u8] = include_bytes!("data/bid_orders.bin");
const ASKS: &[u8] = include_bytes!("data/ask_orders.bin");

const ZERO_FEES: u32 = 0x1;
const FIXED_FEES: u32 = 0x2;

fn put_i64(data: &mut [u8], at: usize, value: i64) {
    data[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_f64(data: &mut [u8], at: usize, value: f64) {
    data[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// The recorded instrument with `edit` applied, and both quotes on it.
fn both(edit: impl Fn(&mut Vec<u8>), lines: &[u8], bids: &[u8], asks: &[u8], amount: u64) {
    let mut raw = INSTR.to_vec();
    edit(&mut raw);
    let state = State::read(&raw).expect("an instrument");
    for base_in in [true, false] {
        let _ = exact_in(&state, lines, bids, asks, base_in, amount);
    }
}

/// An instrument with an empty book: only the pool trades.
fn pool_only(raw: &mut [u8], asset: i64, crncy: i64) {
    put_u32(raw, BID_COUNT, 0);
    put_u32(raw, ASK_COUNT, 0);
    put_u32(raw, BID_BEGIN, NULL);
    put_u32(raw, ASK_BEGIN, NULL);
    put_i64(raw, ASSET_TOKENS, asset);
    put_i64(raw, CRNCY_TOKENS, crncy);
    put_u32(raw, MASK, ZERO_FEES);
}

#[test]
fn a_market_price_at_the_top_of_the_range_is_refused() {
    let mut raw = INSTR.to_vec();
    for at in [LAST_PX, BEST_BID, BEST_ASK] {
        put_i64(&mut raw, at, i64::MAX);
    }
    let state = State::read(&raw).unwrap();
    assert!(exact_in(&state, LINES, BIDS, ASKS, false, 10_000_000).is_none());
    let _ = exact_in(&state, LINES, BIDS, ASKS, true, 1_000_000_000);
}

#[test]
fn a_pool_that_empties_to_zero_on_a_sell_is_refused() {
    // a negative asset reserve: the sold amount brings it to zero.
    let mut raw = INSTR.to_vec();
    pool_only(&mut raw, -5, 1_000_000);
    let state = State::read(&raw).unwrap();
    assert!(exact_in(&state, LINES, BIDS, ASKS, true, 5).is_none());
}

#[test]
fn a_pool_that_empties_to_zero_on_a_buy_is_refused() {
    let mut raw = INSTR.to_vec();
    pool_only(&mut raw, 1_000_000, -10);
    let state = State::read(&raw).unwrap();
    assert!(exact_in(&state, LINES, BIDS, ASKS, false, 10).is_none());
}

#[test]
fn a_currency_reserve_at_the_bottom_of_the_range_is_refused() {
    let mut raw = INSTR.to_vec();
    pool_only(&mut raw, 0, i64::MIN);
    let state = State::read(&raw).unwrap();
    assert!(exact_in(&state, LINES, BIDS, ASKS, false, 10).is_none());
}

#[test]
fn reserves_whose_product_or_sum_leave_the_range_are_refused() {
    for (asset, crncy) in [
        (i64::MAX, i64::MAX),
        (1, i64::MAX),
        (i64::MAX, 1),
        (i64::MIN, i64::MIN),
        (i64::MIN, i64::MAX),
        (-1, -1),
    ] {
        for amount in [1, 1_000, i64::MAX as u64, u64::MAX] {
            both(
                |raw| pool_only(raw, asset, crncy),
                LINES,
                BIDS,
                ASKS,
                amount,
            );
        }
    }
}

#[test]
fn a_fee_that_is_not_a_fee_is_refused() {
    for fee in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        -1.0,
        -0.5,
        -1e300,
        1.0,
        1e300,
    ] {
        let mut raw = INSTR.to_vec();
        put_u32(&mut raw, MASK, FIXED_FEES);
        put_f64(&mut raw, FIXED_FEE, fee);
        let state = State::read(&raw).unwrap();
        assert!(exact_in(&state, LINES, BIDS, ASKS, true, 1_000_000_000).is_none());
        assert!(exact_in(&state, LINES, BIDS, ASKS, false, 10_000_000).is_none());
    }
}

/// One line at `price` holding `qty`, its orders from `begin`.
fn line(price: i64, qty: i64, begin: u32) -> Vec<u8> {
    let mut data = vec![0u8; BOOK_HEADER + LINE];
    let at = BOOK_HEADER;
    put_i64(&mut data, at, price);
    put_i64(&mut data, at + 8, qty);
    put_u32(&mut data, at + 16, NULL);
    put_u32(&mut data, at + 24, 0);
    put_u32(&mut data, at + 32, begin);
    data
}

/// Orders, each `(qty, sum, next)`.
fn orders(list: &[(i64, i64, u32)]) -> Vec<u8> {
    let mut data = vec![0u8; BOOK_HEADER + list.len() * ORDER];
    for (i, (qty, sum, next)) in list.iter().enumerate() {
        let at = BOOK_HEADER + i * ORDER;
        put_i64(&mut data, at, *qty);
        put_i64(&mut data, at + 8, *sum);
        put_u32(&mut data, at + 40, *next);
    }
    data
}

/// The recorded instrument over a one-line book on both sides.
fn one_line(raw: &mut [u8], price: i64) {
    put_u32(raw, BID_BEGIN, 0);
    put_u32(raw, ASK_BEGIN, 0);
    put_u32(raw, BID_COUNT, 1);
    put_u32(raw, ASK_COUNT, 1);
    put_i64(raw, LAST_PX, price);
    put_i64(raw, BEST_BID, price);
    put_i64(raw, BEST_ASK, price);
}

#[test]
fn orders_of_hostile_sizes_are_refused_not_panicked_on() {
    let price = State::read(INSTR).unwrap().market_px();
    let book = orders(&[
        (i64::MIN, i64::MIN, 1),
        (i64::MAX, i64::MAX, 2),
        (-1, -1, NULL),
    ]);
    for qty in [i64::MIN, -1, 0, 1, i64::MAX] {
        for amount in [1, 1_000_000_000, i64::MAX as u64] {
            both(
                |raw| one_line(raw, price),
                &line(price, qty, 0),
                &book,
                &book,
                amount,
            );
        }
    }
}

#[test]
fn orders_that_link_in_a_ring_end_the_walk() {
    // two empty orders naming each other: a walk that follows them never ends.
    let price = State::read(INSTR).unwrap().market_px();
    let ring = orders(&[(0, 0, 1), (0, 0, 0)]);
    for qty in [0, 1, i64::MAX] {
        both(
            |raw| one_line(raw, price),
            &line(price, qty, 0),
            &ring,
            &ring,
            1_000_000_000,
        );
    }
}

#[test]
fn lines_that_link_in_a_ring_end_the_walk() {
    let price = State::read(INSTR).unwrap().market_px();
    let mut lines = vec![0u8; BOOK_HEADER + 2 * LINE];
    for (i, next) in [(0usize, 1u32), (1, 0)] {
        let at = BOOK_HEADER + i * LINE;
        put_i64(&mut lines, at, price);
        put_u32(&mut lines, at + 16, next);
        put_u32(&mut lines, at + 32, NULL);
    }
    both(
        |raw| {
            one_line(raw, price);
            put_u32(raw, BID_COUNT, u32::MAX);
            put_u32(raw, ASK_COUNT, u32::MAX);
        },
        &lines,
        BIDS,
        ASKS,
        1_000_000_000,
    );
}

#[test]
fn the_spot_rate_refuses_a_degenerate_price() {
    assert_eq!(at_rate(0, 1, 1, true, true), None);
    assert_eq!(at_rate(1, 0, 1, true, true), None);
    assert_eq!(at_rate(i64::MAX, 1, u64::MAX, true, true), None);
}

/// A small generator, so the sweep needs no dependency and replays the same.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn pick(&mut self, from: &[i64]) -> i64 {
        from[(self.next() % from.len() as u64) as usize]
    }
}

const EDGES: [i64; 13] = [
    i64::MIN,
    i64::MIN + 1,
    -1_000_000_000,
    -1,
    0,
    1,
    2,
    1_000,
    1_000_000_000,
    1 << 40,
    i64::MAX >> 1,
    i64::MAX - 1,
    i64::MAX,
];

#[test]
fn every_field_at_its_edges_quotes_or_refuses() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut lines = LINES.to_vec();
    let mut bids = BIDS.to_vec();
    let mut asks = ASKS.to_vec();
    for round in 0..20_000 {
        let mut raw = INSTR.to_vec();
        for at in [
            LAST_PX,
            BEST_BID,
            BEST_ASK,
            ASSET_TOKENS,
            CRNCY_TOKENS,
            DEC_FACTOR,
        ] {
            if rng.next().is_multiple_of(3) {
                put_i64(&mut raw, at, rng.pick(&EDGES));
            }
        }
        if rng.next().is_multiple_of(4) {
            put_u32(&mut raw, MASK, rng.next() as u32 & 0x7);
        }
        if rng.next().is_multiple_of(4) {
            put_f64(&mut raw, DAY_VOL, f64::from_bits(rng.next()));
            raw[SPOT_FEE] = rng.next() as u8;
            put_f64(&mut raw, FIXED_FEE, f64::from_bits(rng.next()));
        }
        // the books: a field of one line or one order set to an edge.
        if round % 2 == 1 {
            lines = LINES.to_vec();
            bids = BIDS.to_vec();
            asks = ASKS.to_vec();
            for book in [&mut lines, &mut bids, &mut asks] {
                if book.len() > BOOK_HEADER + 8 {
                    let at = BOOK_HEADER
                        + (rng.next() as usize % (book.len() - BOOK_HEADER - 8)) / 8 * 8;
                    put_i64(book, at, rng.pick(&EDGES));
                }
            }
        }
        let state = State::read(&raw).unwrap();
        let amount = match rng.next() % 4 {
            0 => rng.next(),
            1 => rng.pick(&EDGES).unsigned_abs(),
            _ => rng.next() % 100_000_000_000,
        };
        for base_in in [true, false] {
            let _ = exact_in(&state, &lines, &bids, &asks, base_in, amount);
        }
        let _ = at_rate(
            state.market_px(),
            state.dec,
            amount,
            rng.next() & 1 == 0,
            true,
        );
    }
}
