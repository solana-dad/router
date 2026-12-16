//! **JupLend's programs as the chain has them**: the pools' and the lending
//! market's addresses, the seeds of the accounts a pool derives, and the
//! discriminators this module builds or reads. Each is hashed or derived
//! again from its name in the tests.

use dad_token::pda;
use dad_venue::Address;

/// The program of the pools.
pub const PROGRAM: Address = Address::from_str_const("jupZ4m2GqUCJ5iueMfzQf8khFfH31d4XAQt3RzCT9Vd");

/// The lending market the pools supply to and borrow from: it holds every
/// token a swap moves.
pub const MARKET_PROGRAM: Address =
    Address::from_str_const("jupeiUmn818Jg1ekPURTpr4mFo29p46vygyykFJ3wZC");

/// The program that answers the center price of the pools that ask one. A
/// swap names it on every pool.
pub const ORACLE_PROGRAM: Address =
    Address::from_str_const("jupnw4B6Eqs7ft6rxpzYLJZYSnrpRgPcr589n5Kv4oc");

/// The market's own address, which owns its vaults.
pub const MARKET: Address = Address::from_str_const("7s1da8DduuBFqGra5bJBjpnvL5E9mGzCuMk1Qkh4or2Z");

/// The seeds of the programs' addresses.
pub mod seed {
    /// Alone: [`super::MARKET`].
    pub const MARKET: &[u8] = b"liquidity";
    /// Followed by the token's mint.
    pub const RESERVE: &[u8] = b"reserve";
    /// Followed by the token's mint.
    pub const RATE_MODEL: &[u8] = b"rate_model";
    /// Followed by the token's mint and the pool.
    pub const SUPPLY_POSITION: &[u8] = b"user_supply_position";
    /// Followed by the token's mint and the pool.
    pub const BORROW_POSITION: &[u8] = b"user_borrow_position";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap_in`: the input is exact, the second amount is a minimum.
    pub const SWAP_IN: [u8; 8] = [141, 172, 10, 208, 69, 9, 56, 154];
    /// `swap_out`: the output is exact, the second amount is a maximum.
    pub const SWAP_OUT: [u8; 8] = [206, 36, 149, 14, 163, 132, 148, 1];
}

/// The first eight bytes of an account's data: `sha256("account:<Name>")`.
pub mod account {
    pub const POOL: [u8; 8] = [236, 30, 181, 80, 209, 217, 25, 163];
    pub const RESERVE: [u8; 8] = [21, 18, 59, 135, 120, 20, 31, 12];
    pub const SUPPLY_POSITION: [u8; 8] = [202, 219, 136, 118, 61, 177, 21, 146];
    pub const BORROW_POSITION: [u8; 8] = [73, 126, 65, 123, 220, 126, 197, 24];
}

/// An account of the market for `mint`, and for `pool` where it is the
/// pool's own.
fn of_market(seed: &[u8], mint: &Address, pool: Option<&Address>) -> Option<Address> {
    match pool {
        Some(pool) => pda::find(&[seed, mint.as_ref(), pool.as_ref()], &MARKET_PROGRAM),
        None => pda::find(&[seed, mint.as_ref()], &MARKET_PROGRAM),
    }
    .map(|(key, _)| key)
}

/// What the market keeps of `mint`: its totals and its rates' state.
pub fn reserve(mint: &Address) -> Option<Address> {
    of_market(seed::RESERVE, mint, None)
}

/// How the market's rate of `mint` follows what is borrowed of it.
pub fn rate_model(mint: &Address) -> Option<Address> {
    of_market(seed::RATE_MODEL, mint, None)
}

/// What `pool` supplied of `mint`.
pub fn supply_position(mint: &Address, pool: &Address) -> Option<Address> {
    of_market(seed::SUPPLY_POSITION, mint, Some(pool))
}

/// What `pool` owes of `mint`.
pub fn borrow_position(mint: &Address, pool: &Address) -> Option<Address> {
    of_market(seed::BORROW_POSITION, mint, Some(pool))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_discriminator_is_the_hash_of_its_name() {
        for (name, bytes) in [
            ("global:swap_in", instruction::SWAP_IN),
            ("global:swap_out", instruction::SWAP_OUT),
            ("account:Dex", account::POOL),
            ("account:TokenReserve", account::RESERVE),
            ("account:UserSupplyPosition", account::SUPPLY_POSITION),
            ("account:UserBorrowPosition", account::BORROW_POSITION),
        ] {
            assert_eq!(
                dad_wire::pda::sha256v(&[name.as_bytes()])[..8],
                bytes,
                "{name}"
            );
        }
    }

    /// The accounts a swap on chain named for the pool of a mint against
    /// USDC.
    #[test]
    fn a_pools_accounts_are_derived_from_its_mints() {
        let key = |text: &str| text.parse::<Address>().unwrap();
        let pool = key("B5UUGqshnzEp5XzkbnMn64rpJy5WMFJFU2JP8zd1yBX8");
        let mint = key("72puLt71H93Z9CzHuBRTwFpL4TG3WZUhnoCC7p8gxigu");
        assert_eq!(
            reserve(&mint),
            Some(key("7azQBZTPxJBoq74c538uAURWknrAAZBv5txS7YmgnzgX"))
        );
        assert_eq!(
            rate_model(&mint),
            Some(key("3oupTPkWkbGhcGYMm2fdZwiqv2ynmUTYe7BdW3wvkFv6"))
        );
        assert_eq!(
            supply_position(&mint, &pool),
            Some(key("2iQz3irzPVAfMtK42TB3YcA3hX6y82VhCXqN4UmoE46x"))
        );
        assert_eq!(
            borrow_position(&mint, &pool),
            Some(key("HC1ZDWn6Ch5Af3zTFzgb3vMuFNoVp8WzrFJvWFwqBBdY"))
        );
        assert_eq!(
            pda::find(&[seed::MARKET], &MARKET_PROGRAM).unwrap().0,
            MARKET
        );
    }
}
