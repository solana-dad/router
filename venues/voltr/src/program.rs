//! **Voltr's program as the chain has it**: addresses, seeds and
//! discriminators.

use dad_venue::Address;

/// Voltr's vaults.
pub const PROGRAM: Address = Address::from_str_const("vVoLTRjQmtFpiYoegx285Ze4gsLJ8ZxgFKVcuvmG1a8");

/// The program's own settings, which can stop every deposit or every
/// withdrawal at once.
pub const PROTOCOL: Address =
    Address::from_str_const("4sycXz9Xwevedo6eiXR8QEhY8yrQrkNS4G1deY9tAD2Y");

/// The first seed of [`PROTOCOL`]; of what signs for a vault's idle asset
/// and of what mints its shares, the vault the second.
pub const PROTOCOL_SEED: &[u8] = b"protocol";
pub const IDLE_SEED: &[u8] = b"vault_asset_idle_auth";
pub const MINTER_SEED: &[u8] = b"vault_lp_mint_auth";

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    pub const DEPOSIT: [u8; 8] = [126, 224, 21, 255, 228, 53, 117, 33];
    pub const INSTANT_WITHDRAW: [u8; 8] = [221, 56, 115, 168, 128, 220, 235, 245];
}

/// The first eight bytes of an account's data: `sha256("account:<Name>")`.
pub mod account {
    pub const VAULT: [u8; 8] = [211, 8, 232, 43, 2, 152, 117, 119];
    pub const PROTOCOL: [u8; 8] = [45, 39, 101, 43, 115, 72, 131, 40];
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::pda;

    #[test]
    fn a_discriminator_is_the_hash_of_its_name() {
        for (name, bytes) in [
            ("global:deposit_vault", instruction::DEPOSIT),
            (
                "global:instant_withdraw_vault",
                instruction::INSTANT_WITHDRAW,
            ),
            ("account:Vault", account::VAULT),
            ("account:Protocol", account::PROTOCOL),
        ] {
            let hash = dad_wire::pda::sha256v(&[name.as_bytes()]);
            assert_eq!(hash[..8], bytes, "{name}");
        }
        let protocol = pda::find(&[PROTOCOL_SEED], &PROGRAM).map(|(at, _)| at);
        assert_eq!(protocol, Some(PROTOCOL));
    }
}
