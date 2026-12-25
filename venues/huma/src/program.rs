//! **Huma's program as the chain has it**: addresses, seeds and
//! discriminators.

use dad_venue::Address;

/// Huma's permissionless pools.
pub const PROGRAM: Address =
    Address::from_str_const("HumaXepHnjaRCpjYTokxY4UtaJcmx41prQ8cxGmFC5fn");

/// The program that owns [`HUMA_CONFIG`], which can pause every pool.
pub const CONFIG_PROGRAM: Address =
    Address::from_str_const("EVQ4s1b6N1vmWFDv8PRNc77kufBP8HcrSNWXQAhRsJq9");
pub const HUMA_CONFIG: Address =
    Address::from_str_const("Fh2WKYCJfota6k76gDGnhTELUuhPa7FHQvVza4cE11ja");

/// The one pool that is open, "Huma 2.0 Genesis": its settings, its state,
/// and the address its tokens are held and issued by. Its accounts do not
/// name one another, so a mode is known by the pool it is of.
pub const POOL_CONFIG: Address =
    Address::from_str_const("28hFhD21Nka3stL27a8zZ4nRLgaDVxRYwJgeEVgeakzS");
pub const POOL_STATE: Address =
    Address::from_str_const("iFgP2EbzHUZzMjqbjaagJQ8zmn6as3Hw95aVUKm67od");
pub const POOL_AUTHORITY: Address =
    Address::from_str_const("9936VFvgRmW1STvdgeyPQaKHDx5DwBtbhZkT3HcdL3QK");
/// USDC, what the pool takes and pays.
pub const USDC: Address = Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
/// The pool's account of it.
pub const VAULT: Address = Address::from_str_const("6Xh2Jg9sWJE16VQGppJFTHvQ8Vii3ABUvUF8Pwcwy7Vq");

/// A mode of the pool: what lenders choose between, a token each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub key: Address,
    /// What its account is derived from, and holds.
    pub id: Address,
    pub mint: Address,
}

/// **The pool's two modes**: the one that earns interest (its token is
/// PST), and the one that earns none.
pub const MODES: [Mode; 2] = [
    Mode {
        key: Address::from_str_const("3FhoMDyKzQqxtGxnz9DfysfoGQKvgDnSFjoDGgguDCQN"),
        id: Address::from_str_const("Fr2BGzmFkufAUXNWSWk79juyWrHVCj8AbyzbbvZzhwgz"),
        mint: Address::from_str_const("59obFNBzyTBGowrkif5uK7ojS58vsuWz3ZCvg6tfZAGw"),
    },
    Mode {
        key: Address::from_str_const("AcHvC47rpoMAY22CbHRpp7vsAskRyhyZGYQCqdm4BWcH"),
        id: Address::from_str_const("GdRgKNJTkXTNipKGPWnMSDWCKyRKiGHA9jgdmayJ3rgF"),
        mint: Address::from_str_const("HUPfpnsaJtJGpJxAPNX1vXah7BgYiQYt1c2JMgMumvPs"),
    },
];

/// The first seed of what the program derives: a deployment's state from
/// its settings, and a lender's from the mode and the lender's wallet.
pub const DEPLOYMENT_STATE_SEED: &[u8] = b"deployment_state";
pub const LENDER_STATE_SEED: &[u8] = b"lender_state";

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    pub const DEPOSIT: [u8; 8] = [242, 35, 198, 137, 82, 225, 242, 182];
    pub const INSTANT_WITHDRAW: [u8; 8] = [171, 49, 145, 176, 48, 101, 112, 162];
    /// The account the program keeps of each lender that withdraws.
    pub const CREATE_LENDER: [u8; 8] = [203, 52, 185, 231, 192, 74, 121, 108];
}

/// The first eight bytes of an account's data: `sha256("account:<Name>")`.
pub mod account {
    pub const POOL_CONFIG: [u8; 8] = [26, 108, 14, 123, 116, 230, 129, 43];
    pub const POOL_STATE: [u8; 8] = [247, 237, 227, 245, 215, 195, 222, 70];
    pub const MODE_CONFIG: [u8; 8] = [249, 180, 144, 225, 126, 159, 202, 209];
    pub const DEPLOYMENT_CONFIG: [u8; 8] = [13, 112, 57, 81, 43, 26, 156, 18];
    /// Of [`super::CONFIG_PROGRAM`].
    pub const HUMA_CONFIG: [u8; 8] = [46, 69, 40, 75, 135, 195, 146, 151];
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::address::TOKEN_PROGRAM;
    use dad_token::pda;

    #[test]
    fn a_discriminator_is_the_hash_of_its_name() {
        for (name, bytes) in [
            ("global:deposit", instruction::DEPOSIT),
            ("global:instant_withdraw", instruction::INSTANT_WITHDRAW),
            (
                "global:create_lender_accounts_v2",
                instruction::CREATE_LENDER,
            ),
            ("account:PoolConfig", account::POOL_CONFIG),
            ("account:PoolState", account::POOL_STATE),
            ("account:ModeConfig", account::MODE_CONFIG),
            ("account:DeploymentConfig", account::DEPLOYMENT_CONFIG),
            ("account:HumaConfig", account::HUMA_CONFIG),
        ] {
            let hash = dad_wire::pda::sha256v(&[name.as_bytes()]);
            assert_eq!(hash[..8], bytes, "{name}");
        }
    }

    #[test]
    fn the_pools_addresses_are_the_ones_the_program_derives() {
        let of = |seeds: &[&[u8]]| pda::find(seeds, &PROGRAM).unwrap().0;
        let pool = POOL_CONFIG.as_ref();
        assert_eq!(of(&[b"pool_state", pool]), POOL_STATE);
        assert_eq!(of(&[b"pool_authority", pool]), POOL_AUTHORITY);
        let vault = pda::ata(&POOL_AUTHORITY, &TOKEN_PROGRAM, &USDC);
        assert_eq!(vault, Some(VAULT));
        for mode in MODES {
            assert_eq!(of(&[b"mode_config", pool, mode.id.as_ref()]), mode.key);
            assert_eq!(of(&[b"mode_mint", pool, mode.key.as_ref()]), mode.mint);
        }
    }
}
