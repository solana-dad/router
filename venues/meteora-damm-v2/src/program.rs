//! **The program's address, its two fixed accounts, its discriminators,
//! and the addresses a router derives**: the pool a launch curve's
//! migration makes, from its coin, its quote and a config.

use dad_venue::Address;

const fn at(s: &str) -> Address {
    Address::from_str_const(s)
}

/// The DAMM v2 program.
pub const PROGRAM: Address = at("cpamdpZCGKUy5JxQXB4dcpGPiikHawvSWAd6mEn1sGG");
/// The one authority of every pool's vaults: the program's address for
/// [`seed::POOL_AUTHORITY`].
pub const POOL_AUTHORITY: Address = at("HLnpSz9h2S4hiLQ43rnSD9XkcUThA7B8hQMKmDaiTLcC");
/// The account the program's events are written under.
pub const EVENT_AUTHORITY: Address = at("3rmHSu74h1ZcmAisVcWerTCiRDQbUrBKmcwptYGjHfet");

/// The seeds of the program's addresses.
pub mod seed {
    pub const POOL_AUTHORITY: &[u8] = b"pool_authority";
    pub const EVENT_AUTHORITY: &[u8] = b"__event_authority";
    /// Followed by the config, the larger of the two mints and the
    /// smaller, compared as bytes: a pool made under a config.
    pub const POOL: &[u8] = b"pool";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap2`: the swap this module builds, in each of its modes.
    pub const SWAP2: [u8; 8] = [65, 75, 63, 76, 235, 91, 91, 136];
    /// `swap`: the first swap, an exact input only. Not built here: the
    /// row of the `swap` program's config still knows it.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const POOL: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];
}

/// **The pool of two mints made under `config`**: the program's address
/// for [`seed::POOL`], the config, the larger mint and the smaller,
/// whichever of the two is given first. `None` for one mint twice, which
/// no pool has, and where the derivation has no answer
/// ([`dad_token::pda::find`]).
pub fn config_pool(config: &Address, a: &Address, b: &Address) -> Option<Address> {
    let (larger, smaller) = match a.as_ref().cmp(b.as_ref()) {
        core::cmp::Ordering::Greater => (a, b),
        core::cmp::Ordering::Less => (b, a),
        core::cmp::Ordering::Equal => return None,
    };
    dad_token::pda::find(
        &[
            seed::POOL,
            config.as_ref(),
            larger.as_ref(),
            smaller.as_ref(),
        ],
        &PROGRAM,
    )
    .map(|(address, _)| address)
}

/// **The configs a launch curve's migration makes its pool under**: the
/// seven Meteora publishes for its dynamic bonding curve, one for each
/// fee a migration can choose (the curve's program names them by that
/// choice, `0..=6`): six fixed fees, then a pool whose fees the curve's
/// own config writes. A pool a migration made is at [`config_pool`] of
/// the coin, the quote and one of these.
///
/// The curve's program takes any config of this program whose pools only
/// its own authority may create, on the fee its option fixes: a curve
/// migrated under another such config is at another address, which
/// `successors` does not give, and is found by its account.
pub const MIGRATION_CONFIGS: [Address; 7] = [
    at("7F6dnUcRuyM2TwR8myT1dYypFXpPSxqwKNSFNkxyNESd"),
    at("2nHK1kju6XjphBLbNxpM5XRGFj7p9U8vvNzyZiha1z6k"),
    at("Hv8Lmzmnju6m7kcokVKvwqz7QPmdX9XfKjJsXz8RXcjp"),
    at("2c4cYd4reUYVRAB9kUUkrq55VPyy2FNQ3FDL4o12JXmq"),
    at("AkmQWebAwFvWk55wBoCr5D62C6VVDTzi84NJuD9H7cFD"),
    at("DbCRBj8McvPYHJG1ukj8RE15h2dCNUdTAESG49XpQ44u"),
    at("A8gMrEPJkacWkcb3DGwtJwTe16HktSEfvwtuDh2MCtck"),
];

/// The quotes [`dad_venue::Venue::successors`] looks a coin's migrated
/// pools up in: wrapped SOL and USDC. A curve quoted in another token migrates
/// into a pool [`config_pool`] gives from that quote.
pub const DERIVED_QUOTES: [Address; 2] = [
    dad_token::address::WRAPPED_SOL_MINT,
    at("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
];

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
        assert_eq!(instruction::SWAP2, sighash("global", "swap2"));
        assert_eq!(instruction::SWAP, sighash("global", "swap"));
        assert_eq!(account::POOL, sighash("account", "Pool"));
        assert_ne!(instruction::SWAP2, instruction::SWAP);
    }

    /// The two fixed accounts are the program's own derivations.
    #[test]
    fn the_fixed_accounts_are_derived_from_their_seeds() {
        let derived = |seed: &[u8]| dad_token::pda::find(&[seed], &PROGRAM).map(|(key, _)| key);
        assert_eq!(derived(seed::POOL_AUTHORITY), Some(POOL_AUTHORITY));
        assert_eq!(derived(seed::EVENT_AUTHORITY), Some(EVENT_AUTHORITY));
        assert_ne!(POOL_AUTHORITY, EVENT_AUTHORITY);
    }

    /// A pool made under a config is one address for the config and the
    /// pair, in either order of the mints, the larger first in its seeds;
    /// another config is another pool, and one mint twice is none.
    #[test]
    fn a_config_pool_is_its_config_and_its_two_mints() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let (a, b) = (key(2), key(3));
        let mut seen = Vec::new();
        for config in MIGRATION_CONFIGS {
            let pool = config_pool(&config, &a, &b).unwrap();
            assert_eq!(config_pool(&config, &b, &a), Some(pool));
            let by_hand = |first: &Address, second: &Address| {
                dad_token::pda::find(
                    &[b"pool", config.as_ref(), first.as_ref(), second.as_ref()],
                    &PROGRAM,
                )
                .map(|(address, _)| address)
            };
            assert_eq!(by_hand(&b, &a), Some(pool));
            assert_ne!(by_hand(&a, &b), Some(pool));
            assert_eq!(config_pool(&config, &a, &a), None);
            seen.push(pool);
        }
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), MIGRATION_CONFIGS.len());
    }
}
