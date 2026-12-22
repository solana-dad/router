//! **The program**: its address, its one config, the seeds of a pool's
//! vaults and the discriminators of its two swaps.

use dad_token::pda;
use dad_venue::Address;

/// The program.
pub const PROGRAM: Address = Address::from_str_const("SCALEwAvEK5gtkdHiFzXfPgtk2YwJxPDzaV3aDmR7tA");

/// The program's one config: the address of [`CONFIG_SEED`].
pub const CONFIG: Address = Address::from_str_const("232KbYciAe6ma2VCB6gQyofix8qQwyZd2WYVhpNx8SyR");
/// The seed of [`CONFIG`].
pub const CONFIG_SEED: &[u8] = b"config";

/// The address of the pool of `mints`, mint A first, that `owner` made.
pub fn pool(owner: &Address, mints: [&Address; 2], bump: u8) -> Option<Address> {
    let [a, b] = mints;
    pda::create(
        &[b"pool", owner.as_ref(), a.as_ref(), b.as_ref(), &[bump]],
        &PROGRAM,
    )
}

/// The vault of `mint` in `pool`, and its bump.
pub fn vault(pool: &Address, mint: &Address) -> Option<(Address, u8)> {
    pda::find(&[pool.as_ref(), mint.as_ref()], &PROGRAM)
}

/// The discriminators of its accounts: `sha256("account:<name>")[..8]`.
pub mod account {
    pub const POOL: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];
    pub const PLATFORM_CONFIG: [u8; 8] = [160, 78, 128, 0, 248, 83, 230, 160];
}

/// Its instructions.
pub mod instruction {
    /// `buy`, which gives mint A: `sha256("global:buy")[..8]`.
    pub const BUY: [u8; 8] = [102, 6, 61, 18, 1, 218, 235, 234];
    /// `sell`, which gives mint B: `sha256("global:sell")[..8]`.
    pub const SELL: [u8; 8] = [51, 230, 133, 164, 1, 127, 131, 173];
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
        for (name, discriminator) in [
            ("account:Pool", account::POOL),
            ("account:PlatformConfig", account::PLATFORM_CONFIG),
            ("global:buy", instruction::BUY),
            ("global:sell", instruction::SELL),
        ] {
            assert_eq!(first_eight(name), discriminator, "{name}");
        }
    }

    #[test]
    fn the_addresses_are_the_ones_mainnet_holds() {
        assert_eq!(
            pda::find(&[CONFIG_SEED], &PROGRAM).map(|(found, _)| found),
            Some(CONFIG)
        );
        let pool = Address::from_str_const("H8uPkiqryuZcs4sDiupxpy8wVvU2KqwknyeBimHmavsv");
        let mint = Address::from_str_const("So11111111111111111111111111111111111111112");
        assert_eq!(
            vault(&pool, &mint).map(|(found, _)| found),
            Some(Address::from_str_const(
                "BgtzEYuDFzP2puRjvefKBNyuq5YBAbTPmS9CaQ6mh2kX"
            ))
        );
    }
}
