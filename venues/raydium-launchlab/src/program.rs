//! **The program's address, its fixed accounts, its seeds and its
//! discriminators**, and the addresses that derive from them: a curve, its
//! vaults, its configs, the two vaults its fees are paid into, and the
//! pool a complete curve migrates into.

use dad_token::pda;
use dad_venue::Address;

const fn at(s: &str) -> Address {
    Address::from_str_const(s)
}

/// The LaunchLab program.
pub const PROGRAM: Address = at("LanMV9sAd7wArD4vJFi2qDdfnVhFxYSUg6eADduJ3uj");
/// The one authority of every curve's vaults: the program's address for
/// [`seed::AUTHORITY`].
pub const AUTHORITY: Address = at("WLHv2UAZm6z4KyaaELi5pjdbJh6RESMva1Rnn8pJVVh");
/// The account the program's events are written under.
pub const EVENT_AUTHORITY: Address = at("2DPAtwB8L12vrMRExbLuyGnC7n2J5LNoZQSejeQGpwkr");
/// The owner of every platform's fee vaults, and of every creator's.
pub const PLATFORM_FEE_VAULT_AUTHORITY: Address =
    at("56XVRVAsgWv6ADaxzoNnbL38LMoWKM5WiSAhrAWUbd2p");
pub const CREATOR_FEE_VAULT_AUTHORITY: Address = at("9sHpTfmVpCfP2zexRNK6j38NBchMv1RWpdXPK5NEcZan");

/// The seeds of the program's addresses.
pub mod seed {
    pub const AUTHORITY: &[u8] = b"vault_auth_seed";
    pub const EVENT_AUTHORITY: &[u8] = b"__event_authority";
    pub const PLATFORM_FEE_VAULT_AUTHORITY: &[u8] = b"platform_fee_vault_auth_seed";
    pub const CREATOR_FEE_VAULT_AUTHORITY: &[u8] = b"creator_fee_vault_auth_seed";
    /// Followed by the platform's config and the quote mint.
    pub const PLATFORM_FEE_VAULT: &[u8] = b"platform_fee_vault_seed";
    /// Followed by the creator and the quote mint.
    pub const CREATOR_FEE_VAULT: &[u8] = b"creator_fee_vault_seed";
    /// Followed by the coin and the quote mint, in that order.
    pub const POOL: &[u8] = b"pool";
    /// Followed by the curve and a mint of it.
    pub const POOL_VAULT: &[u8] = b"pool_vault";
    /// Followed by the quote mint, the curve's kind (a byte) and an index
    /// (two bytes, the high one first).
    pub const GLOBAL_CONFIG: &[u8] = b"global_config";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `buy_exact_in`: the quote given, the least of the coin taken.
    pub const BUY_EXACT_IN: [u8; 8] = [250, 234, 13, 123, 213, 156, 19, 236];
    /// `buy_exact_out`: the coin taken, the most of the quote given.
    pub const BUY_EXACT_OUT: [u8; 8] = [24, 211, 116, 40, 105, 3, 153, 56];
    /// `sell_exact_in`: the coin given, the least of the quote taken.
    pub const SELL_EXACT_IN: [u8; 8] = [149, 39, 222, 155, 211, 124, 152, 26];
    /// `sell_exact_out`: the quote taken, the most of the coin given.
    pub const SELL_EXACT_OUT: [u8; 8] = [95, 200, 71, 34, 8, 9, 11, 166];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    /// `PoolState`: a curve. The bytes are those of the pools of two other
    /// programs of the same author: the owner tells them apart.
    pub const POOL_STATE: [u8; 8] = [247, 237, 227, 245, 215, 195, 222, 70];
    /// `GlobalConfig`: one a quote mint, a curve kind and an index.
    pub const GLOBAL_CONFIG: [u8; 8] = [149, 8, 156, 202, 160, 252, 176, 217];
    /// `PlatformConfig`: what the curves of one platform share.
    pub const PLATFORM_CONFIG: [u8; 8] = [160, 78, 128, 0, 248, 83, 230, 160];
}

fn derived(seeds: &[&[u8]], program: &Address) -> Option<Address> {
    pda::find(seeds, program).map(|(address, _)| address)
}

/// **The curve of a coin quoted in `quote_mint`**: one a pair, the coin
/// first. `None` only where the derivation has no answer
/// ([`dad_token::pda::find`]).
pub fn pool(base_mint: &Address, quote_mint: &Address) -> Option<Address> {
    derived(
        &[seed::POOL, base_mint.as_ref(), quote_mint.as_ref()],
        &PROGRAM,
    )
}

/// The vault a curve keeps of `mint`.
pub fn vault(pool: &Address, mint: &Address) -> Option<Address> {
    derived(&[seed::POOL_VAULT, pool.as_ref(), mint.as_ref()], &PROGRAM)
}

/// The global config of a quote mint, a curve kind and an index: where it
/// would be, whether or not the chain has it.
pub fn global_config(quote_mint: &Address, curve_type: u8, index: u16) -> Option<Address> {
    derived(
        &[
            seed::GLOBAL_CONFIG,
            quote_mint.as_ref(),
            &[curve_type],
            &index.to_be_bytes(),
        ],
        &PROGRAM,
    )
}

/// **The token account a platform's fees in `quote_mint` are paid into**:
/// the program's address for [`seed::PLATFORM_FEE_VAULT`], the platform's
/// config and the mint.
///
/// The program took the address without the seed's prefix until
/// 2026-12-07 13:00 UTC, both from then, and only this one from
/// 2026-12-21 13:00 UTC.
pub fn platform_fee_vault(platform_config: &Address, quote_mint: &Address) -> Option<Address> {
    derived(
        &[
            seed::PLATFORM_FEE_VAULT,
            platform_config.as_ref(),
            quote_mint.as_ref(),
        ],
        &PROGRAM,
    )
}

/// **The token account a creator's fees in `quote_mint` are paid into**:
/// the program's address for [`seed::CREATOR_FEE_VAULT`], the creator and
/// the mint. Prefixed since the same day as
/// [`platform_fee_vault`].
pub fn creator_fee_vault(creator: &Address, quote_mint: &Address) -> Option<Address> {
    derived(
        &[
            seed::CREATOR_FEE_VAULT,
            creator.as_ref(),
            quote_mint.as_ref(),
        ],
        &PROGRAM,
    )
}

/// **Where a complete curve migrates to.**
///
/// A curve's pool says which program: Raydium's AMM v4 or its CPMM. The
/// migration is an instruction of its own, sent by the wallet the global
/// config names for it. Into CPMM it creates the pool of the two mints
/// under the CPMM config its platform's config names, at the address the
/// CPMM program creates a pool at: what [`migration::cpmm_pool`]
/// derives. Into AMM v4 it creates the pool of an order-book market the
/// migration names, at the AMM program's address for that market: the
/// market is not derived from the curve, and neither is the pool.
pub mod migration {
    use super::{at, derived, Address};
    use crate::accounts::MigrateType;

    /// Raydium's CPMM program.
    pub const CPMM_PROGRAM: Address = at("CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C");
    /// Raydium's AMM v4 program.
    pub const AMM_V4_PROGRAM: Address = at("675kPX9MHTjS2zt1qfr1NYHuzeLXfQM9H24wFSUt1Mp8");
    /// The CPMM program's seed of a pool, followed by its config and the
    /// two mints, the lower address first.
    pub const CPMM_POOL: &[u8] = b"pool";

    /// **The CPMM pool of two mints under `amm_config`**, given in either
    /// order. `None` for one mint twice.
    pub fn cpmm_pool(amm_config: &Address, a: &Address, b: &Address) -> Option<Address> {
        let (token_0, token_1) = match a.as_ref().cmp(b.as_ref()) {
            core::cmp::Ordering::Less => (a, b),
            core::cmp::Ordering::Greater => (b, a),
            core::cmp::Ordering::Equal => return None,
        };
        derived(
            &[
                CPMM_POOL,
                amm_config.as_ref(),
                token_0.as_ref(),
                token_1.as_ref(),
            ],
            &CPMM_PROGRAM,
        )
    }

    /// **The pool a curve of `migrate_type` migrates into**, and its
    /// program: into CPMM, the pool of the two mints under `amm_config`,
    /// the config the curve's platform names. `None` into AMM v4, whose
    /// pool is of the market the migration names, and for one mint twice.
    pub fn successor(
        migrate_type: MigrateType,
        amm_config: &Address,
        base: &Address,
        quote: &Address,
    ) -> Option<(Address, Address)> {
        match migrate_type {
            MigrateType::Cpmm => Some((CPMM_PROGRAM, cpmm_pool(amm_config, base, quote)?)),
            MigrateType::AmmV4 => None,
        }
    }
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
            (instruction::BUY_EXACT_IN, "buy_exact_in"),
            (instruction::BUY_EXACT_OUT, "buy_exact_out"),
            (instruction::SELL_EXACT_IN, "sell_exact_in"),
            (instruction::SELL_EXACT_OUT, "sell_exact_out"),
        ] {
            assert_eq!(bytes, sighash("global", name), "{name}");
        }
        for (bytes, name) in [
            (account::POOL_STATE, "PoolState"),
            (account::GLOBAL_CONFIG, "GlobalConfig"),
            (account::PLATFORM_CONFIG, "PlatformConfig"),
        ] {
            assert_eq!(bytes, sighash("account", name), "{name}");
        }
    }

    /// The fixed accounts are the program's own derivations.
    #[test]
    fn the_fixed_accounts_are_derived_from_their_seeds() {
        let find = |seed: &[u8]| pda::find(&[seed], &PROGRAM).map(|(key, _)| key);
        assert_eq!(find(seed::AUTHORITY), Some(AUTHORITY));
        assert_eq!(find(seed::EVENT_AUTHORITY), Some(EVENT_AUTHORITY));
        assert_eq!(
            find(seed::PLATFORM_FEE_VAULT_AUTHORITY),
            Some(PLATFORM_FEE_VAULT_AUTHORITY)
        );
        assert_eq!(
            find(seed::CREATOR_FEE_VAULT_AUTHORITY),
            Some(CREATOR_FEE_VAULT_AUTHORITY)
        );
    }

    /// A curve is one address a coin and a quote, the coin first: the same
    /// two mints the other way round are another address. Its vaults are
    /// one a mint, the curve first in their seeds.
    #[test]
    fn a_curve_is_its_coin_then_its_quote() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let (coin, quote) = (key(2), key(3));
        let here = pool(&coin, &quote).unwrap();
        assert_ne!(pool(&quote, &coin), Some(here));
        assert_ne!(pool(&coin, &key(4)), Some(here));
        assert_eq!(
            pda::find(&[b"pool", coin.as_ref(), quote.as_ref()], &PROGRAM).map(|(k, _)| k),
            Some(here)
        );
        let base_vault = vault(&here, &coin).unwrap();
        assert_ne!(vault(&here, &quote), Some(base_vault));
        assert_eq!(
            pda::find(&[b"pool_vault", here.as_ref(), coin.as_ref()], &PROGRAM).map(|(k, _)| k),
            Some(base_vault)
        );
    }

    /// The global config of wrapped SOL's constant product, index 0, is the
    /// one every curve of that quote found on chain was made under.
    #[test]
    fn the_first_config_of_wrapped_sol_is_its_derivation() {
        assert_eq!(
            global_config(&dad_token::address::WRAPPED_SOL_MINT, 0, 0),
            Some(at("6s1xP3hpbAfFoNtUNF8mfHsjr2Bd97JxFJRWLbL6aHuX"))
        );
    }

    /// The two fee vaults of one curve are two addresses, and each is one a
    /// quote mint. Their prefixes keep a platform's vault and a creator's
    /// apart even where the platform's config and the creator are one key.
    #[test]
    fn a_fee_vault_is_its_owner_and_its_quote() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let (platform, creator, quote) = (key(5), key(6), key(7));
        let theirs = platform_fee_vault(&platform, &quote).unwrap();
        assert_ne!(creator_fee_vault(&creator, &quote), Some(theirs));
        assert_ne!(platform_fee_vault(&platform, &key(8)), Some(theirs));
        assert_ne!(creator_fee_vault(&platform, &quote), Some(theirs));
        assert_ne!(
            pda::find(&[platform.as_ref(), quote.as_ref()], &PROGRAM).map(|(k, _)| k),
            Some(theirs)
        );
    }

    /// The fee vaults a buy on mainnet named at slot 481828790, on a curve
    /// of the platform config `4Bu96…fV4` quoted in wrapped SOL, made by
    /// `5xt71…7axu`: the prefixed addresses, not those of the bare seeds.
    #[test]
    fn the_fee_vaults_are_those_mainnet_trades_name() {
        let quote = dad_token::address::WRAPPED_SOL_MINT;
        let platform = at("4Bu96XjU84XjPDSpveTVf6LYGCkfW5FK7SNkREWcEfV4");
        let creator = at("5xt71AuyLHauBnbfR3mQ8xY6E1hR9JbtpE9SoGws7axu");
        assert_eq!(
            platform_fee_vault(&platform, &quote),
            Some(at("5WHMVd3SMtTUNeAtNPaRrJ53saqm9o2agoHQJNZMgem7"))
        );
        assert_eq!(
            creator_fee_vault(&creator, &quote),
            Some(at("Gmck3uYyBMSCfnriUmUoiiAFueq9gVsqk573rdWD47iL"))
        );
    }

    /// A CPMM pool is one address a config and a pair, in either order of
    /// the mints, the lower one first in its seeds.
    #[test]
    fn a_cpmm_pool_is_its_config_and_its_two_mints() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let (config, a, b) = (key(1), key(2), key(3));
        let here = migration::cpmm_pool(&config, &b, &a).unwrap();
        assert_eq!(migration::cpmm_pool(&config, &a, &b), Some(here));
        assert_eq!(
            pda::find(
                &[b"pool", config.as_ref(), a.as_ref(), b.as_ref()],
                &migration::CPMM_PROGRAM
            )
            .map(|(k, _)| k),
            Some(here)
        );
        assert_eq!(migration::cpmm_pool(&config, &a, &a), None);
    }
}
