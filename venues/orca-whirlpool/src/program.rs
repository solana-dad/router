//! **Orca's Whirlpool program as the chain has it**: its address, the seeds
//! of the accounts a pool derives, and the discriminators of the
//! instructions and the accounts this module builds or reads.
//!
//! A discriminator is written as its bytes and hashed again from its name
//! in the tests.

use dad_venue::Address;

/// The Whirlpool program.
pub const PROGRAM: Address = Address::from_str_const("whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc");

/// The config Orca's own pools are made under.
pub const CONFIG: Address = Address::from_str_const("2LecshUwdy9xi7meFgHtFJQNSKk4KdTrcpvaB56dP2NQ");

/// The tick spacings of [`CONFIG`]'s fixed fee tiers, each the index of its
/// tier in a pool's address ([`whirlpool`]).
pub const TIERS: [u16; 9] = [1, 2, 4, 8, 16, 64, 96, 128, 256];

/// The memo program `swap_v2` names: the program writes a memo where a
/// mint withholds a transfer fee, and where the account it pays into
/// requires one.
pub const MEMO_PROGRAM: Address =
    Address::from_str_const("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");

/// The seeds of the accounts a pool derives, and of the pool itself.
pub mod seed {
    /// Followed by the pool and the array's first tick, as decimal text.
    pub const TICK_ARRAY: &[u8] = b"tick_array";
    /// Followed by the pool.
    pub const ORACLE: &[u8] = b"oracle";
    /// Followed by the pools' config, the two mints, and the index of the
    /// fee tier as two little-endian bytes.
    pub const WHIRLPOOL: &[u8] = b"whirlpool";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap`: both mints under the token program.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
    /// `swap_v2`: a token program for each side, and the memo program.
    pub const SWAP_V2: [u8; 8] = [43, 4, 237, 11, 26, 201, 30, 98];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const WHIRLPOOL: [u8; 8] = [63, 149, 209, 12, 225, 128, 99, 9];
    /// A tick array of fixed length.
    pub const TICK_ARRAY: [u8; 8] = [69, 97, 189, 190, 110, 7, 66, 187];
    /// A tick array that is as long as its initialized ticks make it.
    pub const DYNAMIC_TICK_ARRAY: [u8; 8] = [17, 216, 246, 142, 225, 199, 218, 56];
    pub const ORACLE: [u8; 8] = [139, 194, 131, 179, 140, 179, 229, 244];
}

/// The first eight bytes of the event a swap logs: `sha256("event:Traded")`.
pub const TRADED_EVENT: [u8; 8] = [225, 202, 73, 175, 147, 43, 160, 150];

/// The most digits of a tick written as text, and its sign.
const TICK_TEXT_LEN: usize = 11;

/// `n` as decimal text, the way the program writes a tick array's first
/// tick into its seed: no padding, a minus sign for a negative. The bytes
/// are the tail of `out`.
fn decimal(n: i32, out: &mut [u8; TICK_TEXT_LEN]) -> &[u8] {
    let mut left = n.unsigned_abs();
    let mut at = TICK_TEXT_LEN;
    loop {
        at -= 1;
        out[at] = b'0' + (left % 10) as u8;
        left /= 10;
        if left == 0 {
            break;
        }
    }
    if n < 0 {
        at -= 1;
        out[at] = b'-';
    }
    &out[at..]
}

/// The tick array of `pool` whose first tick is `start_tick`, with its
/// bump. `None` only where the derivation has no answer
/// ([`dad_token::pda::find`]).
pub fn tick_array(pool: &Address, start_tick: i32) -> Option<(Address, u8)> {
    let mut text = [0u8; TICK_TEXT_LEN];
    let text = decimal(start_tick, &mut text);
    dad_token::pda::find(&[seed::TICK_ARRAY, pool.as_ref(), text], &PROGRAM)
}

/// The oracle of `pool`, with its bump: an account there is a pool with an
/// adaptive fee. Every swap names the address, whether an account is there
/// or not.
pub fn oracle(pool: &Address) -> Option<(Address, u8)> {
    dad_token::pda::find(&[seed::ORACLE, pool.as_ref()], &PROGRAM)
}

/// **The pool of two mints under `config` at the fee tier `fee_tier_index`**,
/// with its bump. `mint_a` is the lower of the two as bytes, the order the
/// program asks for. The index is the tick spacing on a pool of a fixed fee
/// and the tier's own number on one with an adaptive fee.
///
/// A pool's address takes all four: a mint alone does not find it.
pub fn whirlpool(
    config: &Address,
    mint_a: &Address,
    mint_b: &Address,
    fee_tier_index: u16,
) -> Option<(Address, u8)> {
    dad_token::pda::find(
        &[
            seed::WHIRLPOOL,
            config.as_ref(),
            mint_a.as_ref(),
            mint_b.as_ref(),
            &fee_tier_index.to_le_bytes(),
        ],
        &PROGRAM,
    )
}

/// The pools of two mints at each of [`TIERS`], the mints in either order.
pub fn tiers(a: &Address, b: &Address) -> impl Iterator<Item = Address> {
    let (low, high) = if a < b { (*a, *b) } else { (*b, *a) };
    (TIERS.into_iter())
        .filter_map(move |tier| whirlpool(&CONFIG, &low, &high, tier).map(|(pool, _)| pool))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// JUP and SOL's pool of tick spacing 8, as the chain has it, is named
    /// whichever mint comes first.
    #[test]
    fn the_tiers_of_a_pair_name_its_pool_on_chain() {
        let jup = Address::from_str_const("JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN");
        let sol = Address::from_str_const("So11111111111111111111111111111111111111112");
        let pool = Address::from_str_const("C1MgLojNLWBKADvu9BHdtgzz1oZX4dZ5zGdGcgvvW8Wz");
        for (a, b) in [(jup, sol), (sol, jup)] {
            let named: Vec<Address> = tiers(&a, &b).collect();
            assert_eq!(named.len(), TIERS.len());
            assert_eq!(named[3], pool);
        }
    }

    fn sighash(namespace: &str, name: &str) -> [u8; 8] {
        let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
        let mut out = [0u8; 8];
        out.copy_from_slice(&digest[..8]);
        out
    }

    /// Every discriminator is the hash of the name it is written under.
    #[test]
    fn the_discriminators_are_the_hashes_of_their_names() {
        assert_eq!(instruction::SWAP, sighash("global", "swap"));
        assert_eq!(instruction::SWAP_V2, sighash("global", "swap_v2"));
        for (bytes, name) in [
            (account::WHIRLPOOL, "Whirlpool"),
            (account::TICK_ARRAY, "TickArray"),
            (account::DYNAMIC_TICK_ARRAY, "DynamicTickArray"),
            (account::ORACLE, "Oracle"),
        ] {
            assert_eq!(bytes, sighash("account", name), "{name}");
        }
        assert_eq!(TRADED_EVENT, sighash("event", "Traded"));
    }

    /// A tick is written as the standard library writes it, at both ends
    /// of an i32 and around zero.
    #[test]
    fn a_tick_is_written_as_decimal_text() {
        for n in [
            0,
            1,
            -1,
            9,
            10,
            -10,
            99,
            100,
            5_632,
            -5_632,
            -443_696,
            443_608,
            2_883_584,
            -2_883_584,
            i32::MAX,
            i32::MIN,
            i32::MIN + 1,
        ] {
            let mut out = [0u8; TICK_TEXT_LEN];
            assert_eq!(decimal(n, &mut out), n.to_string().as_bytes(), "{n}");
        }
        let mut x = 0x9E37_79B9u32;
        for _ in 0..20_000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let n = x as i32;
            let mut out = [0u8; TICK_TEXT_LEN];
            assert_eq!(decimal(n, &mut out), n.to_string().as_bytes(), "{n}");
        }
    }

    /// The addresses of a pool the program's own tests name: the tick
    /// arrays of the SOL/USDC pool of spacing 64, by their first ticks.
    #[test]
    fn a_pools_tick_arrays_are_where_the_program_derives_them() {
        let pool = Address::from_str_const("HJPjoWUrhoZzkNfRpHuieeFk9WcZWjwy6PBjZ81ngndJ");
        for (start, address) in [
            (-11_264, "81T5kNuPRkyVzhwbe2RpKR7wmQpGJ7RBkGPdTqyfa5vq"),
            (-5_632, "9K1HWrGKZKfjTnKfF621BmEQdai4FcUz9tsoF41jwz5B"),
            (0, "JCpxMSDRDPBMqjoX7LkhMwro2y6r85Q8E6p5zNdBZyWa"),
            (5_632, "BW2Mr823NUQN7vnVpv5E6yCTnqEXQ3ZnqjZyiywXPcUp"),
            (11_264, "2ezvsnoXdukw5dAAZ4EkW67bmUo8PHRPX8ZDqf76BKtV"),
        ] {
            let (key, bump) = tick_array(&pool, start).unwrap();
            assert_eq!(key.to_string(), address, "{start}");
            // The bump is the one that address is made with.
            let text = start.to_string();
            let made = dad_token::pda::create(
                &[seed::TICK_ARRAY, pool.as_ref(), text.as_bytes(), &[bump]],
                &PROGRAM,
            );
            assert_eq!(made, Some(key), "{start}");
        }
    }

    /// That pool's own address is the one its config, its two mints and
    /// its tick spacing derive, and no other order or index gives it.
    #[test]
    fn a_pool_is_derived_from_its_config_its_mints_and_its_fee_tier() {
        let config = Address::from_str_const("2LecshUwdy9xi7meFgHtFJQNSKk4KdTrcpvaB56dP2NQ");
        let sol = Address::from_str_const("So11111111111111111111111111111111111111112");
        let usdc = Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
        let (pool, bump) = whirlpool(&config, &sol, &usdc, 64).unwrap();
        assert_eq!(
            pool.to_string(),
            "HJPjoWUrhoZzkNfRpHuieeFk9WcZWjwy6PBjZ81ngndJ"
        );
        let made = dad_token::pda::create(
            &[
                seed::WHIRLPOOL,
                config.as_ref(),
                sol.as_ref(),
                usdc.as_ref(),
                &64u16.to_le_bytes(),
                &[bump],
            ],
            &PROGRAM,
        );
        assert_eq!(made, Some(pool));
        assert_ne!(whirlpool(&config, &usdc, &sol, 64).unwrap().0, pool);
        assert_ne!(whirlpool(&config, &sol, &usdc, 8).unwrap().0, pool);
        assert_ne!(whirlpool(&sol, &sol, &usdc, 64).unwrap().0, pool);
    }

    /// A pool's oracle and its arrays are addresses of their own, by pool
    /// and by first tick, the sign of the tick included.
    #[test]
    fn a_pools_addresses_differ_by_pool_and_by_tick() {
        let a = Address::new_from_array([1; 32]);
        let b = Address::new_from_array([2; 32]);
        let all = [
            tick_array(&a, 0),
            tick_array(&a, 88),
            tick_array(&a, -88),
            tick_array(&b, 0),
            oracle(&a),
            oracle(&b),
        ];
        for (i, x) in all.iter().enumerate() {
            assert!(x.is_some());
            for y in all.iter().skip(i + 1) {
                assert_ne!(x.map(|(key, _)| key), y.map(|(key, _)| key));
            }
        }
    }
}
