//! **The two programs a swap calls, their discriminators, and the
//! addresses a router derives**: the pool a launch curve's migration
//! makes, from its coin, its quote and a config.

use dad_venue::Address;

const fn at(s: &str) -> Address {
    Address::from_str_const(s)
}

/// The pools' program: the one a swap calls.
pub const PROGRAM: Address = at("Eo7WjKq67rjJQSZxS6z3YkapzY3eMj6Xy8X5EQVn5UaB");
/// Meteora's vault program: every token of a pool sits in one of its
/// vaults, one per mint, shared by every pool of that mint. A swap calls
/// it to deposit what comes in and to withdraw what goes out.
pub const VAULT_PROGRAM: Address = at("24Uqj9JCLxUeoC3hGfh5W3s9FM9uCHDS2SG3LYwBpyTi");

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap`: an exact input, and the least it may pay. The program's
    /// only swap.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    /// `Pool`, of the pools' program.
    pub const POOL: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];
    /// `Config`, of the pools' program: what a pool is made under.
    pub const CONFIG: [u8; 8] = [155, 12, 170, 224, 30, 250, 204, 130];
    /// `Vault`, of the vault program.
    pub const VAULT: [u8; 8] = [211, 8, 232, 43, 2, 152, 117, 119];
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

/// **The pool of two mints made under `config`**: the program's address
/// for the larger mint, the smaller and the config, whichever of the two
/// is given first. `None` only where the derivation has no answer
/// ([`dad_token::pda::find`]).
pub fn config_pool(config: &Address, a: &Address, b: &Address) -> Option<Address> {
    let (larger, smaller) = ordered(a, b);
    dad_token::pda::find(
        &[larger.as_ref(), smaller.as_ref(), config.as_ref()],
        &PROGRAM,
    )
    .map(|(address, _)| address)
}

/// **The configs a launch curve's migration makes its pool under**: the
/// six the venue publishes, one for each fee a migration can choose
/// (Meteora's dynamic bonding curve names them by that choice, `0..=5`).
/// A pool a migration made is at [`config_pool`] of the coin, the quote
/// and one of these.
pub const MIGRATION_CONFIGS: [Address; 6] = [
    at("8f848CEy8eY6PhJ3VcemtBDzPPSD4Vq7aJczLZ3o8MmX"),
    at("HBxB8Lf14Yj8pqeJ8C4qDb5ryHL7xwpuykz31BLNYr7S"),
    at("7v5vBdUQHTNeqk1HnduiXcgbvCyVEZ612HLmYkQoAkik"),
    at("EkvP7d5yKxovj884d2DwmBQbrHUWRLGK6bympzrkXGja"),
    at("9EZYAJrcqNWNQzP2trzZesP7XKMHA1jEomHzbRsdX8R2"),
    at("8cdKo87jZU2R12KY1BUjjRPwyjgdNjLGqSGQyrDshhud"),
];

/// The quotes [`dad_venue::Venue::derive`] looks a coin's migrated pools
/// up in: wrapped SOL and USDC. A curve quoted in another token migrates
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
        assert_eq!(instruction::SWAP, sighash("global", "swap"));
        assert_eq!(account::POOL, sighash("account", "Pool"));
        assert_eq!(account::CONFIG, sighash("account", "Config"));
        assert_eq!(account::VAULT, sighash("account", "Vault"));
    }

    /// A pool made under a config is one address for the config and the
    /// pair, in either order of the mints: the larger first.
    #[test]
    fn a_config_pool_is_its_config_and_its_two_mints() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let (a, b) = (key(2), key(3));
        let mut seen = Vec::new();
        for config in MIGRATION_CONFIGS {
            let pool = config_pool(&config, &a, &b).unwrap();
            assert_eq!(config_pool(&config, &b, &a), Some(pool));
            assert_eq!(
                dad_token::pda::find(&[b.as_ref(), a.as_ref(), config.as_ref()], &PROGRAM)
                    .map(|(address, _)| address),
                Some(pool)
            );
            assert_ne!(
                dad_token::pda::find(&[a.as_ref(), b.as_ref(), config.as_ref()], &PROGRAM)
                    .map(|(address, _)| address),
                Some(pool)
            );
            seen.push(pool);
        }
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), MIGRATION_CONFIGS.len());
    }
}
