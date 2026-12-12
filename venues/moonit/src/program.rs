//! **The program's address, its one config, its seeds and its
//! discriminators**, and the addresses that derive from them: a coin's
//! curve and the curve's token account.
//!
//! An address that is derived is written as a constant and derived again
//! in the tests; a discriminator is written as its bytes and hashed again
//! from its name. A constant costs nothing on a quote's path.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::Address;

/// The launch-curve program.
pub const PROGRAM: Address = Address::from_str_const("MoonCVVNZFSYkqNXP6bxHLPL6QQJiMagDL3qcqUQTrG");

/// `[b"config_account"]`: the program's one config, which every trade
/// reads its fee and the two wallets the fee is paid to from.
pub const CONFIG: Address = Address::from_str_const("36Eru7v11oU5Pfrojyn5oY3nETA1a1iqsw2WUu6afkM9");

/// The seeds of the program's derived addresses.
pub mod seed {
    pub const CONFIG: &[u8] = b"config_account";
    /// Followed by the coin's mint: the coin's curve.
    pub const CURVE: &[u8] = b"token";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `buy`: SOL in, the coin out, either amount pinned.
    pub const BUY: [u8; 8] = [102, 6, 61, 18, 1, 218, 235, 234];
    /// `sell`: the coin in, SOL out, either amount pinned.
    pub const SELL: [u8; 8] = [51, 230, 133, 164, 1, 127, 131, 173];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const CURVE_ACCOUNT: [u8; 8] = [8, 91, 83, 28, 132, 216, 248, 22];
    pub const CONFIG_ACCOUNT: [u8; 8] = [189, 255, 97, 70, 186, 189, 24, 102];
}

/// **The curve of `mint`**: one per coin. `None` only where the derivation
/// has no answer ([`dad_token::pda::find`]).
pub fn curve(mint: &Address) -> Option<Address> {
    dad_token::pda::find(&[seed::CURVE, mint.as_ref()], &PROGRAM).map(|(address, _)| address)
}

/// **The curve's token account**: the associated account of the curve for
/// its coin, which holds the tokens the curve sells. Every coin of the
/// program is a mint of the token program.
pub fn curve_token_account(curve: &Address, mint: &Address) -> Option<Address> {
    dad_token::pda::ata(curve, &TOKEN_PROGRAM, mint)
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
        assert_eq!(instruction::BUY, sighash("global", "buy"));
        assert_eq!(instruction::SELL, sighash("global", "sell"));
        assert_eq!(account::CURVE_ACCOUNT, sighash("account", "CurveAccount"));
        assert_eq!(account::CONFIG_ACCOUNT, sighash("account", "ConfigAccount"));
    }

    /// The config is the derivation of its seed, and two coins have two
    /// curves, each with its own token account.
    #[test]
    fn the_derived_addresses_are_their_seeds() {
        assert_eq!(
            dad_token::pda::find(&[seed::CONFIG], &PROGRAM).map(|(a, _)| a),
            Some(CONFIG)
        );
        let (a, b) = (
            Address::new_from_array([1; 32]),
            Address::new_from_array([2; 32]),
        );
        let (ca, cb) = (curve(&a).unwrap(), curve(&b).unwrap());
        assert_ne!(ca, cb);
        assert_ne!(
            curve_token_account(&ca, &a).unwrap(),
            curve_token_account(&cb, &b).unwrap()
        );
        // The seed is the curve's own: under another seed the same coin
        // is another address.
        assert_ne!(
            dad_token::pda::find(&[b"curve", a.as_ref()], &PROGRAM).map(|(x, _)| x),
            Some(ca)
        );
    }
}
