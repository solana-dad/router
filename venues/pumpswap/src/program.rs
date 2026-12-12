//! **PumpSwap's program as the chain has it**: its address, the accounts
//! every swap names, the seeds of the derived ones, and the discriminators
//! of the instructions and accounts this module reads or builds.
//!
//! An address that is derived is written as a constant and derived again
//! in the tests; a discriminator is written as its bytes and hashed again
//! from its name. A constant costs nothing on a quote's path.

use dad_venue::Address;

/// The pool program.
pub const PROGRAM: Address = Address::from_str_const("pAMMBay6oceH9fJKBRHGP5D4bD4sWpmSwMn52FMfXEA");

/// The fee program: it owns the pools' `FeeConfig`, which every swap is
/// charged from, and the first family of swaps names it.
pub const FEE_PROGRAM: Address =
    Address::from_str_const("pfeeUxB6jkeY1Hxd7CsFCAjcbHA9rWtchMGdZ6VojVZ");

/// The bonding-curve program a coin is launched on. Its migration creates
/// the coin's pool, signing as the coin's [`pool_authority`].
pub const CURVE_PROGRAM: Address =
    Address::from_str_const("6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P");

/// `[b"global_config"]`: the program's one `GlobalConfig` account.
pub const GLOBAL_CONFIG: Address =
    Address::from_str_const("ADyA8hdefvWN2dbGGWFotbzWxrAvLW83WG6QCVXvJKqw");

/// `[b"__event_authority"]`.
pub const EVENT_AUTHORITY: Address =
    Address::from_str_const("GS4CU59F31iL7aR2Q8zVS8DRrcRnXX1yjQ66TqNVQnaR");

/// `[b"global_volume_accumulator"]`.
pub const GLOBAL_VOLUME_ACCUMULATOR: Address =
    Address::from_str_const("C2aFPdENg4A2HQsmrd5rTw5TaYBX5Ku887cWjbFKtZpw");

/// `[b"fee_config", PROGRAM]` under the fee program: the one `FeeConfig`
/// of every pool.
pub const FEE_CONFIG: Address =
    Address::from_str_const("5PHirr8joyTMp9JMm6nW7hNDVyEYdkzDqazxPD7RaTjx");

/// The mint of USDC: pools quoted in it are charged from a table of their
/// own.
pub const USDC_MINT: Address =
    Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");

/// The mint of wrapped SOL under Token-2022. The fee program counts it as
/// SOL; this module has seen no pool quoted in it and prices none.
pub const WRAPPED_SOL_MINT_2022: Address = dad_token::address::WRAPPED_SOL_MINT_2022;

/// The index of the pool a migration creates: one pool a coin and a quote.
pub const CANONICAL_POOL_INDEX: u16 = 0;

/// The seeds of the derived addresses.
pub mod seed {
    pub const GLOBAL_CONFIG: &[u8] = b"global_config";
    pub const EVENT_AUTHORITY: &[u8] = b"__event_authority";
    pub const GLOBAL_VOLUME_ACCUMULATOR: &[u8] = b"global_volume_accumulator";
    /// Under the fee program, followed by the program whose fees they are.
    pub const FEE_CONFIG: &[u8] = b"fee_config";
    /// Followed by the pool's index (two bytes, little-endian), its
    /// creator, its base mint and its quote mint.
    pub const POOL: &[u8] = b"pool";
    /// Under the bonding-curve program, followed by the coin's mint.
    pub const POOL_AUTHORITY: &[u8] = b"pool-authority";
    /// Followed by the trader.
    pub const USER_VOLUME_ACCUMULATOR: &[u8] = b"user_volume_accumulator";
    /// Followed by the pool's coin creator.
    pub const CREATOR_VAULT: &[u8] = b"creator_vault";
    /// Followed by the pool's base mint.
    pub const POOL_V2: &[u8] = b"pool-v2";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `buy_exact_quote_in_v2`: spend exactly this much quote.
    pub const BUY_EXACT_QUOTE_IN_V2: [u8; 8] = [194, 171, 28, 70, 104, 77, 91, 47];
    /// `buy_v2`: receive exactly this much base.
    pub const BUY_V2: [u8; 8] = [184, 23, 238, 97, 103, 197, 211, 61];
    /// `sell_v2`.
    pub const SELL_V2: [u8; 8] = [93, 246, 130, 60, 231, 233, 64, 178];
    /// `buy_exact_quote_in`, `buy`, `sell`: the first family of swaps, the
    /// one a coin that pays cashback trades with.
    pub const BUY_EXACT_QUOTE_IN: [u8; 8] = [198, 46, 21, 82, 180, 217, 232, 112];
    pub const BUY: [u8; 8] = [102, 6, 61, 18, 1, 218, 235, 234];
    pub const SELL: [u8; 8] = [51, 230, 133, 164, 1, 127, 131, 173];
    /// `init_user_volume_accumulator`.
    pub const INIT_USER_VOLUME_ACCUMULATOR: [u8; 8] = [94, 6, 202, 115, 255, 96, 232, 183];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const POOL: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];
    pub const GLOBAL_CONFIG: [u8; 8] = [149, 8, 156, 202, 160, 252, 176, 217];
    /// The fee program's.
    pub const FEE_CONFIG: [u8; 8] = [143, 52, 146, 187, 219, 123, 76, 155];
    pub const USER_VOLUME_ACCUMULATOR: [u8; 8] = [86, 255, 112, 14, 102, 53, 154, 250];
}

/// **A pool's address**: one for each index, creator and pair of mints.
/// `None` only where the derivation has no answer
/// ([`dad_token::pda::find`]).
pub fn pool(
    index: u16,
    creator: &Address,
    base_mint: &Address,
    quote_mint: &Address,
) -> Option<Address> {
    derived(&[
        seed::POOL,
        &index.to_le_bytes(),
        creator.as_ref(),
        base_mint.as_ref(),
        quote_mint.as_ref(),
    ])
}

/// **Who creates the pool a coin's curve migrates into**: an address of
/// the bonding-curve program, one for each coin. A pool is one a migration
/// made exactly when this is its creator: nobody else can sign as it.
pub fn pool_authority(mint: &Address) -> Option<Address> {
    pool_authority_with_bump(mint).map(|(address, _)| address)
}

/// [`pool_authority`] with its bump. The program derives the address
/// again at every swap, and what that burns goes by the bump.
pub fn pool_authority_with_bump(mint: &Address) -> Option<(Address, u8)> {
    dad_token::pda::find(&[seed::POOL_AUTHORITY, mint.as_ref()], &CURVE_PROGRAM)
}

/// **The pool a coin's curve migrates into**, for the mint the curve is
/// quoted in: the pool of index [`CANONICAL_POOL_INDEX`] created by the
/// coin's [`pool_authority`]. The address is known from the two mints
/// alone, before the curve completes and before the pool exists.
pub fn canonical_pool(mint: &Address, quote_mint: &Address) -> Option<Address> {
    pool(
        CANONICAL_POOL_INDEX,
        &pool_authority(mint)?,
        mint,
        quote_mint,
    )
}

/// The account the program keeps of a trader's volume.
pub fn user_volume_accumulator(trader: &Address) -> Option<Address> {
    user_volume_accumulator_with_bump(trader).map(|(address, _)| address)
}

/// [`user_volume_accumulator`] with its bump: the wallet's, read from the
/// addresses its caller remembers where it lends them
/// ([`dad_token::pda::of_wallet`]).
pub fn user_volume_accumulator_with_bump(trader: &Address) -> Option<(Address, u8)> {
    dad_token::pda::of_wallet(seed::USER_VOLUME_ACCUMULATOR, trader, &PROGRAM)
}

/// Who owns the token account a coin creator's fees are paid into: named
/// by the first family of swaps.
pub fn creator_vault_authority(coin_creator: &Address) -> Option<Address> {
    creator_vault_authority_with_bump(coin_creator).map(|(address, _)| address)
}

/// [`creator_vault_authority`] with its bump.
pub fn creator_vault_authority_with_bump(coin_creator: &Address) -> Option<(Address, u8)> {
    derived_with_bump(&[seed::CREATOR_VAULT, coin_creator.as_ref()])
}

/// An address the first family of swaps names after its own accounts on a
/// pool with a coin creator.
pub fn pool_v2(base_mint: &Address) -> Option<Address> {
    pool_v2_with_bump(base_mint).map(|(address, _)| address)
}

/// [`pool_v2`] with its bump.
pub fn pool_v2_with_bump(base_mint: &Address) -> Option<(Address, u8)> {
    derived_with_bump(&[seed::POOL_V2, base_mint.as_ref()])
}

fn derived(seeds: &[&[u8]]) -> Option<Address> {
    derived_with_bump(seeds).map(|(address, _)| address)
}

fn derived_with_bump(seeds: &[&[u8]]) -> Option<(Address, u8)> {
    dad_token::pda::find(seeds, &PROGRAM)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sighash(namespace: &str, name: &str) -> [u8; 8] {
        let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
        let mut out = [0u8; 8];
        out.copy_from_slice(&digest[..8]);
        out
    }

    /// Every discriminator is the hash of the name it is written under.
    #[test]
    fn the_discriminators_are_the_hashes_of_their_names() {
        for (bytes, name) in [
            (instruction::BUY_EXACT_QUOTE_IN_V2, "buy_exact_quote_in_v2"),
            (instruction::BUY_V2, "buy_v2"),
            (instruction::SELL_V2, "sell_v2"),
            (instruction::BUY_EXACT_QUOTE_IN, "buy_exact_quote_in"),
            (instruction::BUY, "buy"),
            (instruction::SELL, "sell"),
            (
                instruction::INIT_USER_VOLUME_ACCUMULATOR,
                "init_user_volume_accumulator",
            ),
        ] {
            assert_eq!(bytes, sighash("global", name), "{name}");
        }
        for (bytes, name) in [
            (account::POOL, "Pool"),
            (account::GLOBAL_CONFIG, "GlobalConfig"),
            (account::FEE_CONFIG, "FeeConfig"),
            (account::USER_VOLUME_ACCUMULATOR, "UserVolumeAccumulator"),
        ] {
            assert_eq!(bytes, sighash("account", name), "{name}");
        }
    }

    /// Every derived address is the derivation of its seeds.
    #[test]
    fn the_derived_addresses_are_their_seeds() {
        let find = |seeds: &[&[u8]], program: &Address| {
            dad_token::pda::find(seeds, program).map(|(address, _)| address)
        };
        assert_eq!(find(&[seed::GLOBAL_CONFIG], &PROGRAM), Some(GLOBAL_CONFIG));
        assert_eq!(
            find(&[seed::EVENT_AUTHORITY], &PROGRAM),
            Some(EVENT_AUTHORITY)
        );
        assert_eq!(
            find(&[seed::GLOBAL_VOLUME_ACCUMULATOR], &PROGRAM),
            Some(GLOBAL_VOLUME_ACCUMULATOR)
        );
        assert_eq!(
            find(&[seed::FEE_CONFIG, PROGRAM.as_ref()], &FEE_PROGRAM),
            Some(FEE_CONFIG)
        );
        // Under the program itself, the fee config is another address.
        assert_ne!(
            find(&[seed::FEE_CONFIG, PROGRAM.as_ref()], &PROGRAM),
            Some(FEE_CONFIG)
        );
    }

    /// **The pool a migration creates is derived from the coin and its
    /// quote.** Two coins as mainnet migrated them, one quoted in a token
    /// and one in SOL: each pool's own account names this creator and these
    /// mints, and the chain holds it at this address
    /// (`tests/data/README.md`).
    #[test]
    fn a_migrated_pool_is_where_its_coin_and_its_quote_say() {
        let key = |s: &str| s.parse::<Address>().unwrap();
        let coin = key("Hg5Ja55T5wESq4vyFoiVCMeHXtGyVA69X2UHq8hgpump");
        let quote = key("pumpCmXqMfrsAkQ5r49WcJnRayYRqmXz6ae8H7H9Dfn");
        let authority = key("HJg3kPiZjo6LD8aqKMYrV5kSaft7khkEkxpADpoYZzp1");
        let created = key("Cb7ZRgPLhji3Th7htXyKEqbXvNjPpeTvckXuWakBUhXu");
        assert_eq!(pool_authority(&coin), Some(authority));
        assert_eq!(canonical_pool(&coin, &quote), Some(created));
        assert_eq!(
            pool(CANONICAL_POOL_INDEX, &authority, &coin, &quote),
            Some(created)
        );
        // Each part of the derivation is its own: another index, another
        // creator, the two mints the other way round, another quote.
        assert_ne!(pool(1, &authority, &coin, &quote), Some(created));
        assert_ne!(pool(0, &coin, &coin, &quote), Some(created));
        assert_ne!(pool(0, &authority, &quote, &coin), Some(created));
        assert_ne!(canonical_pool(&coin, &USDC_MINT), Some(created));
        assert_ne!(canonical_pool(&quote, &coin), Some(created));
        // The authority is the bonding-curve program's, not the pool
        // program's.
        assert_ne!(
            dad_token::pda::find(&[seed::POOL_AUTHORITY, coin.as_ref()], &PROGRAM)
                .map(|(address, _)| address),
            Some(authority)
        );
        // A coin quoted in SOL: its authority and its pool.
        let coin = key("2xgsMbqnsGRcHNpabViQa5GMKFzbAVX5zvDh6MTVpump");
        assert_eq!(
            pool_authority(&coin),
            Some(key("EtY3dEa4xemSprsdcCdDpk3Casx1CAQHjH4weFSUKfw3"))
        );
        assert_eq!(
            canonical_pool(&coin, &dad_token::address::WRAPPED_SOL_MINT),
            Some(key("2eSL31JZrUWq6wrtjbWd5ySeaTCMzb3myNy9keLEeCiL"))
        );
    }

    /// A trader, a creator and a mint each give their own address, and two
    /// of them never share one.
    #[test]
    fn the_per_key_addresses_differ_by_key_and_by_seed() {
        let a = Address::new_from_array([1; 32]);
        let b = Address::new_from_array([2; 32]);
        let all = [
            user_volume_accumulator(&a),
            user_volume_accumulator(&b),
            creator_vault_authority(&a),
            creator_vault_authority(&b),
            pool_v2(&a),
            pool_v2(&b),
            pool_authority(&a),
            pool_authority(&b),
            canonical_pool(&a, &b),
            canonical_pool(&b, &a),
        ];
        for (i, x) in all.iter().enumerate() {
            assert!(x.is_some());
            for y in all.iter().skip(i + 1) {
                assert_ne!(x, y);
            }
        }
    }
}
