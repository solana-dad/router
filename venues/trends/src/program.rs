//! **The program's address, its seeds and its discriminators**, and the
//! address that derives from them: a coin's curve. The curve names its two
//! vaults.

use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::Address;

/// The launch-curve program.
pub const PROGRAM: Address =
    Address::from_str_const("CURVEmPpijXDTNdqrA9PGP1io2rkgiVXH26xdXVGLLfz");

/// `[b"config"]`: the program's one config, which every swap names and
/// which holds nothing a trade is priced by.
pub const CONFIG: Address = Address::from_str_const("BMejsRsPsaMypBsexufEmEGh8vjxfp2CMVHZE2PTTetj");

/// `[b"pool_authority"]`: the owner of every curve's vaults.
pub const AUTHORITY: Address =
    Address::from_str_const("C6B7knNSF8X8YfW54D8jQvM3VUCifsphHEQZSCyAERoE");

/// `[b"__event_authority"]`: the signer of the program's calls of itself
/// that log its events.
pub const EVENT_AUTHORITY: Address =
    Address::from_str_const("87jkvJSERNjGmzftppK4Kt4Trv6tDh25K66aatP9esXQ");

/// The seeds of the program's derived addresses.
pub mod seed {
    pub const CONFIG: &[u8] = b"config";
    pub const AUTHORITY: &[u8] = b"pool_authority";
    pub const EVENT_AUTHORITY: &[u8] = b"__event_authority";
    /// A curve's, followed by the coin's mint and wrapped SOL's.
    pub const CURVE: &[u8] = b"pool";
}

/// The first eight bytes of an instruction's data: `sha256("global:<name>")`.
pub mod instruction {
    /// `swap`: either way, by the mint of the input's token account.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
}

/// The first eight bytes of an account: `sha256("account:<Name>")`.
pub mod account {
    pub const POOL: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];
}

/// **The curve of `mint`**: one per coin. `None` only where the derivation
/// has no answer ([`dad_token::pda::find`]).
pub fn curve(mint: &Address) -> Option<Address> {
    dad_token::pda::find(
        &[seed::CURVE, mint.as_ref(), WRAPPED_SOL_MINT.as_ref()],
        &PROGRAM,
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
        assert_eq!(instruction::SWAP, sighash("global", "swap"));
        assert_eq!(account::POOL, sighash("account", "Pool"));
    }

    /// The program's own addresses are the derivations of their seeds, and
    /// a coin's curve is where mainnet holds it.
    #[test]
    fn the_derived_addresses_are_their_seeds() {
        let find = |seed: &[u8]| dad_token::pda::find(&[seed], &PROGRAM).map(|(a, _)| a);
        assert_eq!(find(seed::CONFIG), Some(CONFIG));
        assert_eq!(find(seed::AUTHORITY), Some(AUTHORITY));
        assert_eq!(find(seed::EVENT_AUTHORITY), Some(EVENT_AUTHORITY));
        let mint = Address::from_str_const("5ytXYLyMQNFDVucbGca87effpTWNsxNAihNtrGP6TRND");
        assert_eq!(
            curve(&mint),
            Some(Address::from_str_const(
                "24QRmeKvDYwEe8oWvPUxxyb7cM4fQjL6AsZuw6ZuFfkU"
            ))
        );
    }
}
