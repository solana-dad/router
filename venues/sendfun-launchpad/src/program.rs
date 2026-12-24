//! **The program's address, its seeds and its discriminators**, and the
//! addresses that derive from them: a coin's curve, and the partner config a
//! trade names for no partner.

use dad_token::address::SYSTEM_PROGRAM;
use dad_venue::Address;

/// The launch curves' program.
pub const PROGRAM: Address =
    Address::from_str_const("5R1uFyEE4oxqkm7hJDqHq6gXaLVF9dxeF3LF4yz1sfLP");

/// The program that keeps send.fun's partner configs, under which a trade's
/// partner config is derived.
pub const PARTNER_PROGRAM: Address =
    Address::from_str_const("7rrCurqdWFesbzwtYPo95fM8waTtVXgXwCom45x1sfNX");

/// `[b"__event_authority"]`: the signer of the program's calls of itself
/// that log its events.
pub const EVENT_AUTHORITY: Address =
    Address::from_str_const("FJVebqCthxH6JM8vvkJb7yRYA7Emsib1C1vu4ZePSP3T");

/// The partner a trade names when it has none: the System program's
/// address, as the program's own front end names it.
pub const NO_PARTNER: Address = SYSTEM_PROGRAM;

/// The place of the partner among the accounts of a trade, either way.
pub const PARTNER_AT: usize = 9;

/// The seeds of the addresses the program derives.
pub mod seed {
    pub const EVENT_AUTHORITY: &[u8] = b"__event_authority";
    /// A curve's, followed by its coin's mint and its quote mint.
    pub const CURVE: &[u8] = b"bonding_curve";
    /// A partner config's, under [`super::PARTNER_PROGRAM`], followed by the
    /// curve's platform config and the partner.
    pub const PARTNER: &[u8] = b"partner";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `buy_exact_in`: wrapped SOL in, the coin out.
    pub const BUY_EXACT_IN: [u8; 8] = [250, 234, 13, 123, 213, 156, 19, 236];
    /// `sell_exact_in`: the coin in, wrapped SOL out.
    pub const SELL_EXACT_IN: [u8; 8] = [149, 39, 222, 155, 211, 124, 152, 26];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const BONDING_CURVE: [u8; 8] = [23, 183, 248, 55, 96, 216, 172, 96];
    /// Of [`super::PARTNER_PROGRAM`].
    pub const PARTNER_CONFIG: [u8; 8] = [0xd4, 0x6e, 0x6a, 0xfd, 0x42, 0x83, 0x4d, 0x60];
}

/// **The curve of `coin` against `quote`**: one per pair. `None` only where
/// the derivation has no answer ([`dad_token::pda::find`]).
pub fn curve(coin: &Address, quote: &Address) -> Option<Address> {
    dad_token::pda::find(&[seed::CURVE, coin.as_ref(), quote.as_ref()], &PROGRAM)
        .map(|(address, _)| address)
}

/// **The partner config a trade with no partner names**, under the curve's
/// platform config: the platform's default, whose rates the trade pays
/// ([`crate::accounts::PartnerConfig`]).
pub fn no_partner_config(platform_config: &Address) -> Option<Address> {
    dad_token::pda::find(
        &[seed::PARTNER, platform_config.as_ref(), NO_PARTNER.as_ref()],
        &PARTNER_PROGRAM,
    )
    .map(|(address, _)| address)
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

    /// Every discriminator is the hash of the name the program's IDL gives
    /// it.
    #[test]
    fn the_discriminators_are_the_hashes_of_their_names() {
        assert_eq!(instruction::BUY_EXACT_IN, sighash("global", "buy_exact_in"));
        assert_eq!(
            instruction::SELL_EXACT_IN,
            sighash("global", "sell_exact_in")
        );
        assert_eq!(account::BONDING_CURVE, sighash("account", "BondingCurve"));
        assert_eq!(account::PARTNER_CONFIG, sighash("account", "PartnerConfig"));
    }

    /// The program's own addresses are the derivations of their seeds, and
    /// a coin's curve is where mainnet holds it.
    #[test]
    fn the_derived_addresses_are_their_seeds() {
        let find = |seed: &[u8]| dad_token::pda::find(&[seed], &PROGRAM).map(|(a, _)| a);
        assert_eq!(find(seed::EVENT_AUTHORITY), Some(EVENT_AUTHORITY));
        let coin = Address::from_str_const("Ctt9CgPYwGcwgtkSRFEq6ezHwjU42JE8ZM8FDm6dsend");
        assert_eq!(
            curve(&coin, &dad_token::address::WRAPPED_SOL_MINT),
            Some(Address::from_str_const(
                "Ef7q7PER21jsraAbWmadRrCa7HcsyZnm82CCvtc6FrJM"
            ))
        );
        let platform = Address::from_str_const("2PJedAsa7pCnScks2XM3U4o2nPaTvvBmi2553VcCnGWB");
        assert_eq!(
            no_partner_config(&platform),
            Some(Address::from_str_const(
                "B77P3Hvj9xLi4tcFtyjNcf6NjhkQrfJvLkz3nVZnBzec"
            ))
        );
    }
}
