//! **Jupiter Lend Earn's programs as the chain has them**: addresses, seeds
//! and discriminators. The lending market under it is
//! [`dad_venue_juplend::program`]'s.

use dad_venue::Address;

/// The program of the interest-bearing tokens.
pub const PROGRAM: Address = Address::from_str_const("jup3YeL8QhtSx1e253b2FDvsMNC87fDrgQZivbrndc9");

/// The program that keeps the rewards paid on top of the market's interest.
pub const REWARDS_PROGRAM: Address =
    Address::from_str_const("jup7TthsMgcR9Y3L277b8Eo9uboVSmu1utkuXHNUKar");

/// The program's own settings, which mint every token it issues.
pub const ADMIN: Address = Address::from_str_const("5nmGjA4s7ATzpBQXC5RNceRpaJ7pYw2wKsNBWyuSAZV6");

/// The seed of [`ADMIN`].
pub const ADMIN_SEED: &[u8] = b"lending_admin";

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `deposit_with_min_amount_out`: the token lent, all of it.
    pub const DEPOSIT: [u8; 8] = [116, 144, 16, 97, 118, 109, 40, 119];
    /// `redeem_with_min_amount_out`: the interest-bearing token, all of it.
    pub const REDEEM: [u8; 8] = [235, 189, 237, 56, 166, 180, 184, 149];
    /// `withdraw_with_max_shares_burn`: the token taken back is exact.
    pub const WITHDRAW: [u8; 8] = [47, 197, 183, 171, 239, 18, 245, 171];
}

/// The first eight bytes of an account's data: `sha256("account:<Name>")`.
pub mod account {
    pub const LENDING: [u8; 8] = [135, 199, 82, 16, 249, 131, 182, 241];
    pub const REWARDS: [u8; 8] = [166, 72, 71, 131, 172, 74, 166, 181];
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::pda;

    #[test]
    fn a_discriminator_is_the_hash_of_its_name() {
        for (name, bytes) in [
            ("global:deposit_with_min_amount_out", instruction::DEPOSIT),
            ("global:redeem_with_min_amount_out", instruction::REDEEM),
            (
                "global:withdraw_with_max_shares_burn",
                instruction::WITHDRAW,
            ),
            ("account:Lending", account::LENDING),
            ("account:LendingRewardsRateModel", account::REWARDS),
        ] {
            let hash = dad_wire::pda::sha256v(&[name.as_bytes()]);
            assert_eq!(hash[..8], bytes, "{name}");
        }
        let admin = pda::find(&[ADMIN_SEED], &PROGRAM).map(|(at, _)| at);
        assert_eq!(admin, Some(ADMIN));
    }
}
