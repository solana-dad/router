//! **The program's address, the seeds of its wrappers and the
//! discriminators of its two trades.**
//!
//! Saber's `add_decimals` (`saber-hq/saber-periphery`, Apache-2.0) is an
//! Anchor program: an instruction is told by the first eight bytes of the
//! hash of `global:<name>`, an account by those of `account:<Name>`.

use dad_token::pda;
use dad_venue::Address;

/// The program: Saber's `add_decimals`.
pub const PROGRAM: Address =
    Address::from_str_const("DecZY86MU5Gj7kppfUCEmd4LbXXuyZH1yHaP2NTqdiZB");

/// **The wrapper that gives `underlying` `decimals`**, made with `nonce`:
/// the address the program derives it at, which holds the tokens wrapped
/// and mints the wrapped ones. `None` where the nonce gives no address.
pub fn wrapper(underlying: &Address, decimals: u8, nonce: u8) -> Option<Address> {
    pda::create(
        &[b"anchor", underlying.as_ref(), &[decimals], &[nonce]],
        &PROGRAM,
    )
}

/// The first eight bytes of an instruction's data.
pub mod instruction {
    /// `deposit`: gives the underlying token, mints the wrapped one.
    pub const DEPOSIT: [u8; 8] = [242, 35, 198, 137, 82, 225, 242, 182];
    /// `withdraw`: burns the wrapped token, gives the underlying one back.
    pub const WITHDRAW: [u8; 8] = [183, 18, 70, 156, 148, 109, 161, 34];
}

/// The first eight bytes of a wrapper's account (`WrappedToken`).
pub const WRAPPER: [u8; 8] = [28, 41, 198, 163, 189, 149, 175, 142];

#[cfg(test)]
mod tests {
    use super::*;

    /// The wrapper of nine decimals of USDC is at the address mainnet has
    /// it at, with the nonce its account states.
    #[test]
    fn a_wrapper_is_at_the_address_of_its_token_and_its_decimals() {
        let usdc = Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
        let (found, nonce) = pda::find(&[b"anchor", usdc.as_ref(), &[9]], &PROGRAM).unwrap();
        assert_eq!(
            found.to_string(),
            "AnKLLfpMcceM6YXtJ9nGxYekVXqfWy8WNsMZXoQTCVQk"
        );
        assert_eq!(wrapper(&usdc, 9, nonce), Some(found));
    }
}
