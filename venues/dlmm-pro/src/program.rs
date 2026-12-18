//! **Meteora's DLMM Pro program as the chain has it**: its address, the
//! seeds of the accounts a pool derives, and the discriminators of the
//! instruction and the accounts this module builds or reads. Each is hashed
//! or derived again from its name in the tests.

use dad_token::pda;
use dad_venue::Address;

/// The program.
pub const PROGRAM: Address = Address::from_str_const("dPro1D5wiqnGMH8vMDG23jh35btTHoWdyqXjqkqxe8n");

/// The address that holds every pool's reserves, and the program's circuit
/// breaker once an operator made one ([`crate::accounts::swaps_off`]).
pub const POOL_AUTHORITY: Address =
    Address::from_str_const("FSUXyUKbTJ4A5Ccz5M6Uo4J2myc3RsDKTPU9vZwyeXru");

/// The memo program a swap names: the program writes a memo where the
/// account it pays into requires one.
pub const MEMO_PROGRAM: Address =
    Address::from_str_const("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");

/// The address the program logs its events through, a call into itself.
pub const EVENT_AUTHORITY: Address =
    Address::from_str_const("6D8NF9HL6eTrheURXz9fLvrL1L7Uzfy5JAA2bCAUEN13");

/// The seeds of the program's addresses.
pub mod seed {
    /// Followed by the pool and the array's index as an i32, little-endian.
    pub const TICK_ARRAY: &[u8] = b"tick_array";
    /// Followed by the pool.
    pub const BITMAP_EXTENSION: &[u8] = b"bitmap";
    /// Followed by the pool.
    pub const ORACLE: &[u8] = b"oracle";
    /// Alone.
    pub const POOL_AUTHORITY: &[u8] = b"pool_auth";
    /// Alone.
    pub const EVENT_AUTHORITY: &[u8] = b"__event_authority";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap`: the input is exact, the second amount is a minimum.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
    /// `swap_partial_fill`: the input is at most, what the walk cannot
    /// fill (or what is past a tick it is told to stop at) stays with the
    /// trader.
    pub const SWAP_PARTIAL_FILL: [u8; 8] = [139, 73, 134, 66, 95, 129, 56, 200];
}

/// The first eight bytes of an account's data: `sha256("account:<Name>")`.
pub mod account {
    pub const POOL: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];
    pub const TICK_ARRAY: [u8; 8] = [69, 97, 189, 190, 110, 7, 66, 187];
    pub const BITMAP_EXTENSION: [u8; 8] = [60, 150, 36, 219, 97, 128, 139, 153];
    pub const ORACLE: [u8; 8] = [139, 194, 131, 179, 140, 179, 229, 244];
    /// What the pool authority holds once an operator made the switch of
    /// every pool.
    pub const CIRCUIT_BREAKER: [u8; 8] = [123, 141, 226, 182, 3, 205, 19, 253];
}

/// The address of the pool's array of index `index`.
pub fn tick_array(pool: &Address, index: i32) -> Option<Address> {
    pda::find(
        &[seed::TICK_ARRAY, pool.as_ref(), &index.to_le_bytes()],
        &PROGRAM,
    )
    .map(|(key, _)| key)
}

/// The address of the pool's bitmap extension, whether one is there or not.
pub fn bitmap_extension(pool: &Address) -> Option<Address> {
    pda::find(&[seed::BITMAP_EXTENSION, pool.as_ref()], &PROGRAM).map(|(key, _)| key)
}

/// The address of the pool's oracle.
pub fn oracle(pool: &Address) -> Option<Address> {
    pda::find(&[seed::ORACLE, pool.as_ref()], &PROGRAM).map(|(key, _)| key)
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
            ("global:swap_partial_fill", instruction::SWAP_PARTIAL_FILL),
            ("account:Pool", account::POOL),
            ("account:TickArray", account::TICK_ARRAY),
            (
                "account:TickArrayBitmapExtension",
                account::BITMAP_EXTENSION,
            ),
            ("account:Oracle", account::ORACLE),
            ("account:CircuitBreaker", account::CIRCUIT_BREAKER),
        ] {
            assert_eq!(first_eight(name), bytes, "{name}");
        }
    }

    #[test]
    fn the_programs_own_addresses_are_derived_from_their_seeds() {
        for (seed, address) in [
            (seed::POOL_AUTHORITY, POOL_AUTHORITY),
            (seed::EVENT_AUTHORITY, EVENT_AUTHORITY),
        ] {
            assert_eq!(pda::find(&[seed], &PROGRAM).unwrap().0, address);
        }
    }
}
