//! **The program's address, the authority of its pools, its seeds and its
//! discriminators, and the address a pool is created at.**

use dad_token::pda;
use dad_venue::Address;

const fn at(s: &str) -> Address {
    Address::from_str_const(s)
}

/// The Raydium CPMM program.
pub const PROGRAM: Address = at("CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C");

/// The one authority of every pool's vaults: the program's address for
/// [`seed::AUTHORITY`].
pub const AUTHORITY: Address = at("GpMZbSM2GgvTKHJirzeGfMFoaZ8UR2X7F4v8vHTvxFbL");

/// The bump [`AUTHORITY`] is derived with: the first, counting down from
/// 255, that gives the program an address. A pool's account keeps the
/// bump its vaults are signed for with, and the program signs with that
/// byte: a pool that states another has vaults nobody signs for.
pub const AUTHORITY_BUMP: u8 = 253;

/// The seeds of the program's addresses.
pub mod seed {
    pub const AUTHORITY: &[u8] = b"vault_and_lp_mint_auth_seed";
    /// With the config's index, two bytes, the high one first.
    pub const AMM_CONFIG: &[u8] = b"amm_config";
    /// With the config's address and the pool's two mints, the lower
    /// address first.
    pub const POOL: &[u8] = b"pool";
    /// With the pool's address and a mint of the pool: that mint's vault.
    pub const POOL_VAULT: &[u8] = b"pool_vault";
    /// With the pool's address: the account its swaps write a price to.
    pub const OBSERVATION: &[u8] = b"observation";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap_base_input`: the input pinned, a minimum of the output.
    pub const SWAP_BASE_INPUT: [u8; 8] = [143, 190, 90, 218, 196, 30, 51, 222];
    /// `swap_base_output`: the output pinned, a maximum of the input.
    pub const SWAP_BASE_OUTPUT: [u8; 8] = [55, 217, 98, 86, 163, 74, 180, 173];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    /// `PoolState`. The bytes are those of the pools of two other
    /// programs of the same author: the owner tells them apart.
    pub const POOL_STATE: [u8; 8] = [247, 237, 227, 245, 215, 195, 222, 70];
    /// `AmmConfig`.
    pub const AMM_CONFIG: [u8; 8] = [218, 244, 33, 104, 203, 203, 43, 111];
}

/// The first eight bytes of the event a swap logs:
/// `sha256("event:SwapEvent")`. Other programs name an event so: it is
/// this program's inside this program's own instruction.
pub const SWAP_EVENT: [u8; 8] = [64, 198, 205, 232, 38, 8, 113, 226];

/// The config of `index`: the program's address for [`seed::AMM_CONFIG`]
/// and the index, whether or not the chain has it.
pub fn amm_config(index: u16) -> Option<Address> {
    pda::find(&[seed::AMM_CONFIG, &index.to_be_bytes()], &PROGRAM).map(|(key, _)| key)
}

/// **The address the program creates the pool of `amm_config` and two
/// mints at**, given in either order: its address for [`seed::POOL`], the
/// config and the mints, the lower address first, as the program orders a
/// pool's two tokens. `None` for one mint twice, which no pool has.
///
/// It is where a pool is created unless its creator signs for another
/// address, which the program takes as well: a pool can be elsewhere,
/// and is then found by its account alone. A pool's address is of its
/// config and of both its mints: a coin alone gives none.
pub fn pool(amm_config: &Address, mint_a: &Address, mint_b: &Address) -> Option<Address> {
    let (token_0, token_1) = match mint_a.as_ref().cmp(mint_b.as_ref()) {
        core::cmp::Ordering::Less => (mint_a, mint_b),
        core::cmp::Ordering::Greater => (mint_b, mint_a),
        core::cmp::Ordering::Equal => return None,
    };
    pda::find(
        &[
            seed::POOL,
            amm_config.as_ref(),
            token_0.as_ref(),
            token_1.as_ref(),
        ],
        &PROGRAM,
    )
    .map(|(key, _)| key)
}

/// **The configs a launch curve's migration makes its pool under**: those
/// of indexes 0, 11 and 15 ([`amm_config`]). A launch curve that migrates
/// into this program makes the pool of its two mints under the config its
/// platform names, which the platform's admin sets and can
/// change, at [`pool`] of the coin, the quote and that config. Where each
/// comes from, the platforms' accounts that name it:
///
/// - 0 and 11: the platforms of the recorded curves quoted in wrapped
///   SOL; 11 is the config of both recorded migrations;
/// - 15: the platform `FfYek5vEz23cMkWsdJwG2oa6EphsvXSHrGpdALN4g6W1`, as
///   its recorded curve's case holds it (a curve quoted in another token
///   than wrapped SOL or USDC) and as the chain held it at slot
///   474,891,119; no recorded migration is under it.
///
/// A curve of a platform that names another config moves to another address,
/// which `successors` does not give: the curve names it
/// ([`dad_venue::Pool::successor`]), and a scan finds its account.
pub const MIGRATION_CONFIGS: [Address; 3] = [
    at("D4FPEruKEHrG5TenZ2mpDGEfu1iUvTiqBxvpU8HLBvC2"),
    at("CRRS5ieQmBrZjWhcj99JuGrT5tyuWDaGAXLXLFjbAtjQ"),
    at("GtdipqAcw8eAYxGcANs3vpN7UaN7UH7u89Kd8wPqLThd"),
];

/// The quotes [`dad_venue::Venue::successors`] looks a coin's migrated
/// pools up in: wrapped SOL and USDC. A curve quoted in another token migrates
/// into a pool [`pool`] gives from that quote.
pub const DERIVED_QUOTES: [Address; 2] = [
    dad_token::address::WRAPPED_SOL_MINT,
    at("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
];

/// The vault the program creates for `mint` on the pool at `pool`: its
/// address for [`seed::POOL_VAULT`], the pool and the mint. A pool's
/// account names its two vaults: this is what they are derived from.
pub fn vault(pool: &Address, mint: &Address) -> Option<Address> {
    pda::find(&[seed::POOL_VAULT, pool.as_ref(), mint.as_ref()], &PROGRAM).map(|(key, _)| key)
}

/// The account the swaps of the pool at `pool` write a price to: the
/// program's address for [`seed::OBSERVATION`] and the pool. A pool's
/// account names it.
pub fn observation(pool: &Address) -> Option<Address> {
    pda::find(&[seed::OBSERVATION, pool.as_ref()], &PROGRAM).map(|(key, _)| key)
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
        assert_eq!(
            instruction::SWAP_BASE_INPUT,
            sighash("global", "swap_base_input")
        );
        assert_eq!(
            instruction::SWAP_BASE_OUTPUT,
            sighash("global", "swap_base_output")
        );
        assert_eq!(account::POOL_STATE, sighash("account", "PoolState"));
        assert_eq!(account::AMM_CONFIG, sighash("account", "AmmConfig"));
        assert_eq!(SWAP_EVENT, sighash("event", "SwapEvent"));
        assert_ne!(instruction::SWAP_BASE_INPUT, instruction::SWAP_BASE_OUTPUT);
        assert_ne!(account::POOL_STATE, account::AMM_CONFIG);
    }

    /// The authority is the program's own derivation, with the first bump
    /// that gives one.
    #[test]
    fn the_authority_is_derived_from_its_seed() {
        assert_eq!(
            pda::find(&[seed::AUTHORITY], &PROGRAM),
            Some((AUTHORITY, AUTHORITY_BUMP))
        );
        // The two bumps above it give no address: 253 is the first.
        for bump in [255u8, 254] {
            assert_eq!(pda::create(&[seed::AUTHORITY, &[bump]], &PROGRAM), None);
        }
        assert_eq!(
            pda::create(&[seed::AUTHORITY, &[AUTHORITY_BUMP]], &PROGRAM),
            Some(AUTHORITY)
        );
    }

    /// A config is the program's address for its index, the index written
    /// with its high byte first: four configs read from the chain.
    #[test]
    fn a_config_is_derived_from_its_index() {
        for (index, config) in [
            (0u16, "D4FPEruKEHrG5TenZ2mpDGEfu1iUvTiqBxvpU8HLBvC2"),
            (5, "BgxH5ifebqHDuiADWKhLjXGP5hWZeZLoCdmeWJLkRqLP"),
            (11, "CRRS5ieQmBrZjWhcj99JuGrT5tyuWDaGAXLXLFjbAtjQ"),
            (14, "52MZUkNsRYzP4gn2mCaLTVtJQy2tpoF79hp5K1HhAxxX"),
        ] {
            assert_eq!(amm_config(index), Some(at(config)), "{index}");
        }
        // The configs a migration makes its pool under are of their
        // indexes too.
        assert_eq!([0, 11, 15].map(amm_config), MIGRATION_CONFIGS.map(Some));
        // 256 is `[1, 0]`: the low byte first would be the config of 1.
        assert_eq!(
            amm_config(256),
            pda::find(&[seed::AMM_CONFIG, &[1, 0]], &PROGRAM).map(|(key, _)| key)
        );
        assert_ne!(amm_config(256), amm_config(1));
    }

    /// A pool's address is of its config and its two mints, the lower
    /// first whichever way they are given, and its vaults and its
    /// observation account are of the pool: three pools read from the
    /// chain, on three configs.
    #[test]
    fn a_pool_is_at_the_address_of_its_config_and_its_two_mints() {
        let wrapped_sol = at("So11111111111111111111111111111111111111112");
        let usdc = at("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
        struct Read {
            config: u16,
            mint_a: Address,
            mint_b: Address,
            pool: Address,
            vault_a: Address,
            observation: Address,
        }
        for read in [
            Read {
                config: 5,
                mint_a: wrapped_sol,
                mint_b: usdc,
                pool: at("47hq28mcL7q5GhBg7epyGF2dnuJd4MKFt8QhT7CzYUp4"),
                vault_a: at("9tAoQUNB1wKnBSUyc6ukg2pWbeofZJVHxur2UaRBZNZc"),
                observation: at("AwXcFysn5vntDyiGo9hXDhTMFSg2in7hxj8ED51oZgqo"),
            },
            Read {
                config: 14,
                mint_a: wrapped_sol,
                mint_b: at("9b2sbaPg1YDxDaXbh6h9aESZiijKL4CVuJjnwDZPbonk"),
                pool: at("AKRh2tJ3ZR4DLiXWiCapjHtNvxYSeDQKhSH9xQBMr76t"),
                vault_a: at("5FwJZsdWvV4hL1togeUiKCDazK3gQwLTYPL97dKqVCk2"),
                observation: at("7tUEY6AXMauuPG9dS7aY3qixeAdbvQnxiAGL3zZQU7p9"),
            },
            Read {
                config: 0,
                mint_a: at("USD1ttGY1N17NEEHLmELoaybftRBUSErhqYiQzvEmuB"),
                mint_b: at("G2dJVAF27n4xBGjftmrpTydiUGb5eCjferW3KDRubonk"),
                pool: at("BZ24oRW27D2CAxsAgp2SzZixhwVSRJp2d1SsrYpsHWQ7"),
                vault_a: at("2W2pYkSYFyFPmsHCmCpFWJbXkKavDuxWwRXfYypLmP1m"),
                observation: at("9Nedihx8SV2kmyiERpUh78Su2Gst6cnAdZxUMnLwAAJk"),
            },
        ] {
            let config = amm_config(read.config).unwrap();
            let created = Some(read.pool);
            assert_eq!(pool(&config, &read.mint_a, &read.mint_b), created);
            assert_eq!(pool(&config, &read.mint_b, &read.mint_a), created);
            // Another config is another pool.
            let other = amm_config(read.config + 1).unwrap();
            assert_ne!(pool(&other, &read.mint_a, &read.mint_b), created);
            // The mints with the higher first are not the program's seeds.
            let (low, high) = if read.mint_a.as_ref() < read.mint_b.as_ref() {
                (read.mint_a, read.mint_b)
            } else {
                (read.mint_b, read.mint_a)
            };
            let unordered = pda::find(
                &[seed::POOL, config.as_ref(), high.as_ref(), low.as_ref()],
                &PROGRAM,
            )
            .map(|(key, _)| key);
            assert_ne!(unordered, created);
            assert_eq!(vault(&read.pool, &read.mint_a), Some(read.vault_a));
            assert_ne!(vault(&read.pool, &read.mint_b), Some(read.vault_a));
            assert_eq!(observation(&read.pool), Some(read.observation));
            assert_eq!(pool(&config, &read.mint_a, &read.mint_a), None);
        }
    }
}
