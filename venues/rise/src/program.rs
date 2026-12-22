//! **The program's address, its seeds and its discriminators**, and the
//! addresses that derive from them.

use dad_venue::Address;

/// The markets' program.
pub const PROGRAM: Address = Address::from_str_const("RiseP9yY3UnMxd1df7mgGJiR39frg9QGsr1ro3zxrDq");

/// The seeds of the addresses the program derives.
pub mod seed {
    /// The signer of the program's calls of itself that log its events.
    pub const EVENT_AUTHORITY: &[u8] = b"__event_authority";
    /// A market's, followed by its coin's mint.
    pub const MARKET: &[u8] = b"market";
    /// The team's vault of a collateral, followed by the collateral's mint.
    pub const TEAM_VAULT: &[u8] = b"team_vault";
    /// A market's reflection vault, followed by the market.
    pub const REFLECTION_VAULT: &[u8] = b"reflection_vault";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `buy`: the collateral in, the coin out.
    pub const BUY: [u8; 8] = [102, 6, 61, 18, 1, 218, 235, 234];
    /// `sell`: the coin in, the collateral out.
    pub const SELL: [u8; 8] = [51, 230, 133, 164, 1, 127, 131, 173];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const MARKET: [u8; 8] = [219, 190, 213, 55, 0, 227, 198, 154];
}

fn find(seeds: &[&[u8]]) -> Option<Address> {
    dad_token::pda::find(seeds, &PROGRAM).map(|(address, _)| address)
}

/// **The market of `coin`**: one per coin. `None` only where the derivation
/// has no answer ([`dad_token::pda::find`]), here and below.
pub fn market(coin: &Address) -> Option<Address> {
    find(&[seed::MARKET, coin.as_ref()])
}

/// The team's vault of `collateral`, one for all its markets.
pub fn team_vault(collateral: &Address) -> Option<Address> {
    find(&[seed::TEAM_VAULT, collateral.as_ref()])
}

/// The reflection vault of `market`, named by every trade.
pub fn reflection_vault(market: &Address) -> Option<Address> {
    find(&[seed::REFLECTION_VAULT, market.as_ref()])
}

/// `[b"__event_authority"]`.
pub const EVENT_AUTHORITY: Address =
    Address::from_str_const("ENW2gVxLHf3p4EFxAxC3mi7EoMFRoqKWGou1PvSBFQQc");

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
        assert_eq!(instruction::BUY, sighash("global", "buy"));
        assert_eq!(instruction::SELL, sighash("global", "sell"));
        assert_eq!(account::MARKET, sighash("account", "Market"));
    }

    /// The derived addresses are where mainnet holds them.
    #[test]
    fn the_derived_addresses_are_their_seeds() {
        assert_eq!(find(&[seed::EVENT_AUTHORITY]), Some(EVENT_AUTHORITY));
        let coin = Address::from_str_const("EMdcVnAigQDBLFj2KQafvFKeBhMhac7LafZv2LTsrise");
        assert_eq!(
            market(&coin),
            Some(Address::from_str_const(
                "9akRrSgLmVgJayrdYPygwV4U3YXrAMud2fYS98QMjeRR"
            ))
        );
    }
}
