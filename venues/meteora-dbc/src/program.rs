//! **The program's address, its fixed accounts, its seeds and its
//! discriminators**, and the addresses that derive from them: a pool, its
//! vaults, and the pool a curve's migration creates.

use dad_venue::Address;

const fn at(s: &str) -> Address {
    Address::from_str_const(s)
}

/// The dynamic bonding curve program.
pub const PROGRAM: Address = at("dbcij3LWUppWqq96dh6gJWwBifmcGfLSB5D4DuSMaqN");
/// The one authority of every pool's vaults: the program's address for
/// [`seed::POOL_AUTHORITY`].
pub const POOL_AUTHORITY: Address = at("FhVo3mqL8PW5pH5U2CN4XE33DokiyZnUwuGpH2hmHLuM");
/// The account the program's events are written under.
pub const EVENT_AUTHORITY: Address = at("8Ks12pbrD6PXxfty1hVQiE9sc289zgU1zHkvXhrSdriF");

/// The seeds of the program's addresses.
pub mod seed {
    pub const POOL_AUTHORITY: &[u8] = b"pool_authority";
    pub const EVENT_AUTHORITY: &[u8] = b"__event_authority";
    /// Followed by the config, the larger of the two mints and the
    /// smaller, compared as bytes.
    pub const POOL: &[u8] = b"pool";
    /// Followed by the mint and the pool.
    pub const TOKEN_VAULT: &[u8] = b"token_vault";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap`: an exact input, and the least it may pay.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
    /// `swap2`: two amounts and a mode.
    pub const SWAP2: [u8; 8] = [65, 75, 63, 76, 235, 91, 91, 136];
    /// `swap2_with_transfer_hook`: the only swap of a pool whose coin
    /// calls a program on transfer. Not built here.
    pub const SWAP2_WITH_TRANSFER_HOOK: [u8; 8] = [183, 93, 153, 40, 24, 230, 194, 151];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    /// `VirtualPool`: a curve.
    pub const VIRTUAL_POOL: [u8; 8] = [213, 224, 5, 209, 98, 69, 119, 92];
    /// `TransferHookPool`: a curve whose coin calls a program on
    /// transfer. The same layout.
    pub const TRANSFER_HOOK_POOL: [u8; 8] = [237, 219, 184, 23, 42, 189, 169, 35];
    /// `PoolConfig`: what the curves of one partner share.
    pub const POOL_CONFIG: [u8; 8] = [26, 108, 14, 123, 116, 230, 129, 43];
    /// `ConfigWithTransferHook`: a `PoolConfig`, then the hook's program.
    pub const CONFIG_WITH_TRANSFER_HOOK: [u8; 8] = [40, 220, 194, 251, 41, 199, 123, 253];
}

/// The two mints of a pool in the order its address takes them: the
/// larger first, compared as bytes.
fn ordered<'a>(a: &'a Address, b: &'a Address) -> (&'a Address, &'a Address) {
    if a.as_ref() > b.as_ref() {
        (a, b)
    } else {
        (b, a)
    }
}

/// **The curve of a coin under a config**: one pool a config and a pair
/// of mints, whichever of the two is the coin. `None` only where the
/// derivation has no answer ([`dad_token::pda::find`]).
///
/// The config is part of the address: a coin alone does not give its
/// pool.
pub fn pool(config: &Address, base_mint: &Address, quote_mint: &Address) -> Option<Address> {
    let (larger, smaller) = ordered(base_mint, quote_mint);
    derived(
        &[
            seed::POOL,
            config.as_ref(),
            larger.as_ref(),
            smaller.as_ref(),
        ],
        &PROGRAM,
    )
}

/// The vault a pool keeps of `mint`.
pub fn vault(mint: &Address, pool: &Address) -> Option<Address> {
    derived(&[seed::TOKEN_VAULT, mint.as_ref(), pool.as_ref()], &PROGRAM)
}

fn derived(seeds: &[&[u8]], program: &Address) -> Option<Address> {
    dad_token::pda::find(seeds, program).map(|(address, _)| address)
}

/// **Where a complete curve migrates to**: the two programs, the configs
/// of theirs the venue publishes for each migration fee option, and the
/// pool's address under each.
///
/// The migration is an instruction of its own, sent by whoever sends it,
/// and it names the config of the other program the new pool is made
/// under. The curve's program takes any such config whose pools only its
/// own authority may create, on the option's terms where the option
/// fixes them (its fee, no schedule, no vault config, the whole range of
/// prices, activation by time); the venue publishes one for each option,
/// and those are the ones here. A pool made under another config that
/// meets the program's rule would be at another address: none was seen.
pub mod migration {
    use super::{at, derived, ordered, Address};
    use crate::accounts::MigrationOption;

    /// Meteora's first constant-product program (DAMM v1).
    pub const DAMM_V1_PROGRAM: Address = at("Eo7WjKq67rjJQSZxS6z3YkapzY3eMj6Xy8X5EQVn5UaB");
    /// Meteora DAMM v2.
    pub const DAMM_V2_PROGRAM: Address = at("cpamdpZCGKUy5JxQXB4dcpGPiikHawvSWAd6mEn1sGG");

    /// The DAMM v1 config of each migration fee option, `0..=5`.
    pub const DAMM_V1_CONFIGS: [Address; 6] = [
        at("8f848CEy8eY6PhJ3VcemtBDzPPSD4Vq7aJczLZ3o8MmX"),
        at("HBxB8Lf14Yj8pqeJ8C4qDb5ryHL7xwpuykz31BLNYr7S"),
        at("7v5vBdUQHTNeqk1HnduiXcgbvCyVEZ612HLmYkQoAkik"),
        at("EkvP7d5yKxovj884d2DwmBQbrHUWRLGK6bympzrkXGja"),
        at("9EZYAJrcqNWNQzP2trzZesP7XKMHA1jEomHzbRsdX8R2"),
        at("8cdKo87jZU2R12KY1BUjjRPwyjgdNjLGqSGQyrDshhud"),
    ];

    /// The DAMM v2 config of each migration fee option, `0..=6`: the six
    /// fixed fees, then the pool whose fees the curve's config writes.
    pub const DAMM_V2_CONFIGS: [Address; 7] = [
        at("7F6dnUcRuyM2TwR8myT1dYypFXpPSxqwKNSFNkxyNESd"),
        at("2nHK1kju6XjphBLbNxpM5XRGFj7p9U8vvNzyZiha1z6k"),
        at("Hv8Lmzmnju6m7kcokVKvwqz7QPmdX9XfKjJsXz8RXcjp"),
        at("2c4cYd4reUYVRAB9kUUkrq55VPyy2FNQ3FDL4o12JXmq"),
        at("AkmQWebAwFvWk55wBoCr5D62C6VVDTzi84NJuD9H7cFD"),
        at("DbCRBj8McvPYHJG1ukj8RE15h2dCNUdTAESG49XpQ44u"),
        at("A8gMrEPJkacWkcb3DGwtJwTe16HktSEfvwtuDh2MCtck"),
    ];

    /// The seed of a DAMM v2 pool made under a config, followed by the
    /// config, the larger mint and the smaller.
    pub const DAMM_V2_POOL: &[u8] = b"pool";

    /// The DAMM v2 pool of two mints under `config`.
    pub fn damm_v2_pool(config: &Address, a: &Address, b: &Address) -> Option<Address> {
        let (larger, smaller) = ordered(a, b);
        derived(
            &[
                DAMM_V2_POOL,
                config.as_ref(),
                larger.as_ref(),
                smaller.as_ref(),
            ],
            &DAMM_V2_PROGRAM,
        )
    }

    /// The DAMM v1 pool of two mints under `config`: the larger mint, the
    /// smaller, the config.
    pub fn damm_v1_pool(config: &Address, a: &Address, b: &Address) -> Option<Address> {
        let (larger, smaller) = ordered(a, b);
        derived(
            &[larger.as_ref(), smaller.as_ref(), config.as_ref()],
            &DAMM_V1_PROGRAM,
        )
    }

    /// **The pool a curve of `base` and `quote` migrates into**, and the
    /// program it is of, by the config's migration option and migration
    /// fee option: the pool of the two mints under the config the venue
    /// publishes for that option. `None` for a fee option the program
    /// the curve migrates to has no config for.
    pub fn successor(
        option: MigrationOption,
        fee_option: u8,
        base: &Address,
        quote: &Address,
    ) -> Option<(Address, Address)> {
        let at = usize::from(fee_option);
        match option {
            MigrationOption::DammV1 => {
                let pool = damm_v1_pool(DAMM_V1_CONFIGS.get(at)?, base, quote)?;
                Some((DAMM_V1_PROGRAM, pool))
            }
            MigrationOption::DammV2 => {
                let pool = damm_v2_pool(DAMM_V2_CONFIGS.get(at)?, base, quote)?;
                Some((DAMM_V2_PROGRAM, pool))
            }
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
            (instruction::SWAP, "swap"),
            (instruction::SWAP2, "swap2"),
            (
                instruction::SWAP2_WITH_TRANSFER_HOOK,
                "swap2_with_transfer_hook",
            ),
        ] {
            assert_eq!(bytes, sighash("global", name), "{name}");
        }
        for (bytes, name) in [
            (account::VIRTUAL_POOL, "VirtualPool"),
            (account::TRANSFER_HOOK_POOL, "TransferHookPool"),
            (account::POOL_CONFIG, "PoolConfig"),
            (account::CONFIG_WITH_TRANSFER_HOOK, "ConfigWithTransferHook"),
        ] {
            assert_eq!(bytes, sighash("account", name), "{name}");
        }
    }

    /// The two fixed accounts are the program's own derivations.
    #[test]
    fn the_fixed_accounts_are_derived_from_their_seeds() {
        let find = |seed: &[u8]| dad_token::pda::find(&[seed], &PROGRAM).map(|(key, _)| key);
        assert_eq!(find(seed::POOL_AUTHORITY), Some(POOL_AUTHORITY));
        assert_eq!(find(seed::EVENT_AUTHORITY), Some(EVENT_AUTHORITY));
        assert_ne!(POOL_AUTHORITY, EVENT_AUTHORITY);
    }

    /// A pool is one address a config and a pair, whichever mint is named
    /// first, and another for another config or another mint. Its vaults
    /// are one a mint.
    #[test]
    fn a_pool_is_its_config_and_its_two_mints_in_either_order() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let (config, a, b) = (key(1), key(2), key(3));
        let here = pool(&config, &a, &b).unwrap();
        assert_eq!(pool(&config, &b, &a), Some(here));
        assert_ne!(pool(&key(4), &a, &b), Some(here));
        assert_ne!(pool(&config, &a, &key(5)), Some(here));
        // The larger mint goes first: the same seeds by hand.
        let by_hand = dad_token::pda::find(
            &[seed::POOL, config.as_ref(), b.as_ref(), a.as_ref()],
            &PROGRAM,
        )
        .map(|(address, _)| address);
        assert_eq!(by_hand, Some(here));
        let base_vault = vault(&a, &here).unwrap();
        assert_ne!(vault(&b, &here), Some(base_vault));
        assert_ne!(vault(&a, &key(6)), Some(base_vault));
        assert_eq!(
            dad_token::pda::find(&[seed::TOKEN_VAULT, a.as_ref(), here.as_ref()], &PROGRAM)
                .map(|(address, _)| address),
            Some(base_vault)
        );
    }

    /// The pool a migration creates is one address a config and a pair
    /// under each of the two programs, in either order of the mints, and
    /// the two programs do not share one.
    #[test]
    fn a_migrated_pool_is_its_config_and_its_two_mints() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let (a, b) = (key(2), key(3));
        let mut seen = Vec::new();
        for config in migration::DAMM_V2_CONFIGS {
            let pool = migration::damm_v2_pool(&config, &a, &b).unwrap();
            assert_eq!(migration::damm_v2_pool(&config, &b, &a), Some(pool));
            assert_eq!(
                dad_token::pda::find(
                    &[b"pool", config.as_ref(), b.as_ref(), a.as_ref()],
                    &migration::DAMM_V2_PROGRAM
                )
                .map(|(address, _)| address),
                Some(pool)
            );
            seen.push(pool);
        }
        for config in migration::DAMM_V1_CONFIGS {
            let pool = migration::damm_v1_pool(&config, &a, &b).unwrap();
            assert_eq!(migration::damm_v1_pool(&config, &b, &a), Some(pool));
            assert_eq!(
                dad_token::pda::find(
                    &[b.as_ref(), a.as_ref(), config.as_ref()],
                    &migration::DAMM_V1_PROGRAM
                )
                .map(|(address, _)| address),
                Some(pool)
            );
            seen.push(pool);
        }
        for (i, x) in seen.iter().enumerate() {
            for y in seen.iter().skip(i + 1) {
                assert_ne!(x, y);
            }
        }
    }
}
