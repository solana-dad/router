//! **Raydium CLMM's program as the chain has it**: its address, the seeds
//! of the accounts a pool derives, and the discriminators of the
//! instruction and the accounts this module builds or reads.
//!
//! A discriminator is written as its bytes and hashed again from its name
//! in the tests.

use dad_venue::Address;

/// The concentrated-liquidity program.
pub const PROGRAM: Address =
    Address::from_str_const("CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK");

/// The memo program `swap_v2` names: a transfer of a Token-2022 mint that
/// requires a memo gets one.
pub const MEMO_PROGRAM: Address =
    Address::from_str_const("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");

/// The seeds of the accounts a pool derives.
pub mod seed {
    /// Followed by the pool and the array's first tick, as four big-endian
    /// bytes.
    pub const TICK_ARRAY: &[u8] = b"tick_array";
    /// Followed by the pool.
    pub const BITMAP_EXTENSION: &[u8] = b"pool_tick_array_bitmap_extension";
    /// Followed by the config's number, as two big-endian bytes.
    pub const AMM_CONFIG: &[u8] = b"amm_config";
    /// Followed by the pool's config and its two mints, the lower first.
    pub const POOL: &[u8] = b"pool";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap`: the first swap, both mints under the token program. Not
    /// built here: what the self-check counts as a trade.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
    /// `swap_v2`: both directions, the input or the output pinned.
    pub const SWAP_V2: [u8; 8] = [43, 4, 237, 11, 26, 201, 30, 98];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const POOL_STATE: [u8; 8] = [247, 237, 227, 245, 215, 195, 222, 70];
    pub const AMM_CONFIG: [u8; 8] = [218, 244, 33, 104, 203, 203, 43, 111];
    pub const TICK_ARRAY_STATE: [u8; 8] = [192, 155, 85, 205, 49, 249, 129, 42];
    pub const TICK_ARRAY_BITMAP_EXTENSION: [u8; 8] = [60, 150, 36, 219, 97, 128, 139, 153];
    pub const OBSERVATION_STATE: [u8; 8] = [122, 174, 197, 53, 129, 9, 165, 132];
}

/// The tick array of `pool` whose first tick is `start_tick`. `None` only
/// where the derivation has no answer ([`dad_token::pda::find`]).
pub fn tick_array(pool: &Address, start_tick: i32) -> Option<Address> {
    tick_array_of(&PROGRAM, pool, start_tick)
}

/// The bitmap extension of `pool`: which tick arrays are initialized past
/// the ones the pool's own bitmap covers. Every swap names it.
pub fn bitmap_extension(pool: &Address) -> Option<Address> {
    bitmap_extension_of(&PROGRAM, pool)
}

/// [`tick_array`] under `program`: a program built from this one's source
/// derives its arrays by the same seeds.
pub fn tick_array_of(program: &Address, pool: &Address, start_tick: i32) -> Option<Address> {
    derived(
        program,
        &[seed::TICK_ARRAY, pool.as_ref(), &start_tick.to_be_bytes()],
    )
}

/// [`bitmap_extension`] under `program`.
pub fn bitmap_extension_of(program: &Address, pool: &Address) -> Option<Address> {
    derived(program, &[seed::BITMAP_EXTENSION, pool.as_ref()])
}

/// How many fee configs [`PROGRAM`] has, numbered from none.
pub const CONFIGS: u16 = 21;

/// The pools of two mints under each of [`PROGRAM`]'s [`CONFIGS`], the
/// mints in either order.
pub fn tiers(a: &Address, b: &Address) -> impl Iterator<Item = Address> {
    let (low, high) = if a < b { (*a, *b) } else { (*b, *a) };
    (0..CONFIGS).filter_map(move |n| {
        let config = derived(&PROGRAM, &[seed::AMM_CONFIG, &n.to_be_bytes()])?;
        let seeds = [seed::POOL, config.as_ref(), low.as_ref(), high.as_ref()];
        derived(&PROGRAM, &seeds)
    })
}

fn derived(program: &Address, seeds: &[&[u8]]) -> Option<Address> {
    dad_token::pda::find(seeds, program).map(|(address, _)| address)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// JUP and SOL's pool under config 2, as the chain has it, is named
    /// whichever mint comes first.
    #[test]
    fn the_tiers_of_a_pair_name_its_pool_on_chain() {
        let jup = Address::from_str_const("JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN");
        let sol = Address::from_str_const("So11111111111111111111111111111111111111112");
        let pool = Address::from_str_const("EZVkeboWeXygtq8LMyENHyXdF5wpYrtExRNH9UwB1qYw");
        for (a, b) in [(jup, sol), (sol, jup)] {
            let named: Vec<Address> = tiers(&a, &b).collect();
            assert_eq!(named.len(), usize::from(CONFIGS));
            assert_eq!(named[2], pool);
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
            (account::POOL_STATE, "PoolState"),
            (account::AMM_CONFIG, "AmmConfig"),
            (account::TICK_ARRAY_STATE, "TickArrayState"),
            (
                account::TICK_ARRAY_BITMAP_EXTENSION,
                "TickArrayBitmapExtension",
            ),
            (account::OBSERVATION_STATE, "ObservationState"),
        ] {
            assert_eq!(bytes, sighash("account", name), "{name}");
        }
    }

    /// A pool's arrays are one address per first tick, the sign of the tick
    /// included, and none of them is the bitmap extension.
    #[test]
    fn a_pools_addresses_differ_by_pool_and_by_tick() {
        let a = Address::new_from_array([1; 32]);
        let b = Address::new_from_array([2; 32]);
        let all = [
            tick_array(&a, 0),
            tick_array(&a, 60),
            tick_array(&a, -60),
            tick_array(&b, 0),
            bitmap_extension(&a),
            bitmap_extension(&b),
        ];
        for (i, x) in all.iter().enumerate() {
            assert!(x.is_some());
            for y in all.iter().skip(i + 1) {
                assert_ne!(x, y);
            }
        }
    }
}
