//! **The program's address, its seeds and its discriminators**, and the
//! addresses that derive from them: a coin's curve and its two vaults.

use dad_token::address::TOKEN_PROGRAM;
use dad_token::pda;
use dad_venue::Address;

/// The launch-curve program.
pub const PROGRAM: Address =
    Address::from_str_const("5U3EU2ubXtK84QcRjWVmYt9RaDyA8gKxdUrPFXmZyaki");

/// VIRTUAL's mint: what every curve is paid in. It is a legacy SPL Token
/// mint, and so is every coin's.
pub const VIRTUAL_MINT: Address =
    Address::from_str_const("3iQL8BFS2vE7mww4ehAqQHAsbmRNCrPxizWAT2Zfyr9y");

/// The program's account that owns what its fee is paid into.
pub const PLATFORM: Address =
    Address::from_str_const("933jV351WDG23QTcHPqLFJxyYRrEPWRTR3qoPWi3jwEL");

/// [`PLATFORM`]'s associated account of VIRTUAL: every trade's fee goes
/// there.
pub const PLATFORM_VAULT: Address =
    Address::from_str_const("A4AEqBri5nCoCtSR6CNtQUMun5HfozzvqJNakXeaZZJM");

/// The seeds of the program's derived addresses.
pub mod seed {
    /// A curve's, followed by the coin's mint.
    pub const CURVE: &[u8] = b"vpool";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `buy`: an exact amount of the coin, for at most so much VIRTUAL.
    pub const BUY: [u8; 8] = [102, 6, 61, 18, 1, 218, 235, 234];
    /// `sell`: an exact amount of the coin, for at least so much VIRTUAL.
    pub const SELL: [u8; 8] = [51, 230, 133, 164, 1, 127, 131, 173];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const VIRTUALS_POOL: [u8; 8] = [71, 118, 5, 203, 5, 98, 135, 116];
}

/// **The curve of `mint`**: one per coin. `None` only where the derivation
/// has no answer ([`dad_token::pda::find`]).
pub fn curve(mint: &Address) -> Option<Address> {
    pda::find(&[seed::CURVE, mint.as_ref()], &PROGRAM).map(|(address, _)| address)
}

/// **A curve's account of `mint`**, its associated one, and the bump the
/// program searches for again in every trade.
pub fn vault(curve: &Address, mint: &Address) -> Option<(Address, u8)> {
    pda::ata_with_bump(curve, &TOKEN_PROGRAM, mint)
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
        assert_eq!(instruction::BUY, sighash("global", "buy"));
        assert_eq!(instruction::SELL, sighash("global", "sell"));
        assert_eq!(account::VIRTUALS_POOL, sighash("account", "VirtualsPool"));
    }

    /// A coin's curve is where mainnet holds it, and the fee's account is
    /// its owner's associated one.
    #[test]
    fn the_derived_addresses_are_their_seeds() {
        assert_eq!(
            pda::ata(&PLATFORM, &TOKEN_PROGRAM, &VIRTUAL_MINT),
            Some(PLATFORM_VAULT)
        );
        let mint = Address::from_str_const("CL5RZtvcRA3Vhuc2NRtfNJyrAnb8fym8UCiT955Uvirt");
        assert_eq!(
            curve(&mint),
            Some(Address::from_str_const(
                "BhTapnBj8rvzDacSgnftMooiUydNuzp6BBspsGBkHMYc"
            ))
        );
    }
}
