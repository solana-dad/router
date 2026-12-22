//! **Crema's concentrated-liquidity program as the chain has it**: its
//! address, the seeds of the accounts a pool derives, and the
//! discriminators of the instruction and the accounts this module builds or
//! reads. Each is hashed or derived again from its name in the tests.

use dad_token::pda;
use dad_venue::Address;

/// The program.
pub const PROGRAM: Address =
    Address::from_str_const("CLMM9tUoggJu2wagPkkqs9eFG4BWhVBZWkP1qv3Sp7tR");

/// The seeds of the program's addresses.
pub mod seed {
    /// Followed by the pool and the array's index as a u16, little-endian.
    pub const TICK_ARRAY: &[u8] = b"tick_array";
    /// Followed by the pool.
    pub const TICK_ARRAY_MAP: &[u8] = b"tick_array_map";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap`: the direction, the side pinned, the amount, the other
    /// side's limit and a price limit.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
}

/// The first eight bytes of an account's data: `sha256("account:<Name>")`.
pub mod account {
    pub const POOL: [u8; 8] = [170, 160, 33, 122, 149, 217, 183, 244];
    pub const TICK_ARRAY: [u8; 8] = [69, 97, 189, 190, 110, 7, 66, 187];
    pub const TICK_ARRAY_MAP: [u8; 8] = [108, 203, 48, 165, 116, 213, 96, 221];
}

/// The address of the pool's tick array of index `index`.
pub fn tick_array(pool: &Address, index: u16) -> Option<Address> {
    pda::find(
        &[seed::TICK_ARRAY, pool.as_ref(), &index.to_le_bytes()],
        &PROGRAM,
    )
    .map(|(key, _)| key)
}

/// The address of the pool's map of the arrays that hold a tick.
pub fn tick_array_map(pool: &Address) -> Option<Address> {
    pda::find(&[seed::TICK_ARRAY_MAP, pool.as_ref()], &PROGRAM).map(|(key, _)| key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_eight(name: &str) -> [u8; 8] {
        dad_wire::pda::sha256v(&[name.as_bytes()])[..8]
            .try_into()
            .unwrap()
    }

    #[test]
    fn a_discriminator_is_the_hash_of_its_name() {
        for (name, bytes) in [
            ("global:swap", instruction::SWAP),
            ("account:Clmmpool", account::POOL),
            ("account:TickArray", account::TICK_ARRAY),
            ("account:TickArrayMap", account::TICK_ARRAY_MAP),
        ] {
            assert_eq!(first_eight(name), bytes, "{name}");
        }
    }

    /// The addresses of a pool's map and of an array of it, against the
    /// ones mainnet holds.
    #[test]
    fn a_pools_addresses_are_the_ones_mainnet_holds() {
        let pool = Address::from_str_const("DV569UDdnjkYWJDnpJfJZE4HyzYKYyRGowtdPQrFUZpm");
        assert_eq!(
            tick_array_map(&pool).unwrap().to_string(),
            "2noodfNtCXZiw1sjYCXDKML4QcAjh6HMW8SgAZ5W4opq"
        );
        assert_eq!(
            tick_array(&pool, 129).unwrap().to_string(),
            "4KUrL6jAaCx1kgapAo3kkCZKEPwWQWZurUGWBtT2GPD2"
        );
    }
}
