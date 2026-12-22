//! **The program's address, its seed and its discriminators**, and the one
//! address that derives from them: a coin's curve. The curve's two vaults
//! are accounts it names, not addresses derived from it.

use dad_venue::Address;

/// The launch-curve program.
pub const PROGRAM: Address = Address::from_str_const("MEME4gfGe6itEpxgM1xaBVmiFF5XuCTc4oVXUE5w56F");

/// The seed of a coin's curve, followed by the coin's mint.
pub const CURVE_SEED: &[u8] = b"bonding-curve";

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap`: either way, the input pinned, the two token accounts named.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
    /// `buy`: wrapped SOL in, the coin out, from the signer's own accounts.
    pub const BUY: [u8; 8] = [102, 6, 61, 18, 1, 218, 235, 234];
    /// `sell`: the coin in, wrapped SOL out, the same way.
    pub const SELL: [u8; 8] = [51, 230, 133, 164, 1, 127, 131, 173];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const BONDING_CURVE: [u8; 8] = [23, 183, 248, 55, 96, 216, 172, 96];
}

/// **The curve of `mint`**: one per coin. `None` only where the derivation
/// has no answer ([`dad_token::pda::find`]).
pub fn curve(mint: &Address) -> Option<Address> {
    dad_token::pda::find(&[CURVE_SEED, mint.as_ref()], &PROGRAM).map(|(address, _)| address)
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
        assert_eq!(instruction::SWAP, sighash("global", "swap"));
        assert_eq!(instruction::BUY, sighash("global", "buy"));
        assert_eq!(instruction::SELL, sighash("global", "sell"));
        assert_eq!(account::BONDING_CURVE, sighash("account", "BondingCurve"));
    }

    /// A coin's curve is where mainnet holds it.
    #[test]
    fn a_curve_is_derived_from_its_coin() {
        let mint = Address::from_str_const("efda41TuuXSvznUjahTmkuvimD13iJqJDMChkGRmeme");
        assert_eq!(
            curve(&mint),
            Some(Address::from_str_const(
                "2PWyMpiEjv6EBN3gKkpjZhczpG3KGZLFhNzMcPwsXNEo"
            ))
        );
    }
}
