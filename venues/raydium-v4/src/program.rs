//! **The program's address, the authority of its pools, and the tags of
//! its swaps.**

use dad_token::pda;
use dad_venue::Address;

const fn at(s: &str) -> Address {
    Address::from_str_const(s)
}

/// The Raydium AMM v4 program.
pub const PROGRAM: Address = at("675kPX9MHTjS2zt1qfr1NYHuzeLXfQM9H24wFSUt1Mp8");

/// The authority of a pool's vaults where the pool was made with
/// [`AUTHORITY_NONCE`], as every pool found on chain was: the program's
/// address for [`seed::AUTHORITY`] and that nonce.
pub const AUTHORITY: Address = at("5Q544fKrFoe6tsEbD7S8EmxGTJYAKtTVhAW5Q5pge4j1");

/// The nonce [`AUTHORITY`] is derived with: the first one, counting down
/// from 255, that gives the program an address.
pub const AUTHORITY_NONCE: u64 = 254;

/// The seeds of the program's addresses.
pub mod seed {
    pub const AUTHORITY: &[u8] = b"amm authority";
}

/// **The authority of a pool made with `nonce`.** A pool's account keeps
/// the nonce it was made with, and the program signs for the pool's vaults
/// as the address of that nonce. [`AUTHORITY`] is the answer for
/// [`AUTHORITY_NONCE`], with nothing derived; any other nonce of a byte is
/// derived, and `None` where it gives no address. A nonce past one byte is
/// `None` too: the program reads the low byte of it (a nonce of 510 trades
/// under the authority of 254), but a pool's creation stores a byte, and
/// the module takes no other.
pub fn authority(nonce: u64) -> Option<Address> {
    if nonce == AUTHORITY_NONCE {
        return Some(AUTHORITY);
    }
    let nonce = u8::try_from(nonce).ok()?;
    pda::create(&[seed::AUTHORITY, &[nonce]], &PROGRAM)
}

/// The first byte of an instruction's data: the program's tag for it.
pub mod instruction {
    /// `swap_base_in`: an exact input, with the accounts of the pool's
    /// order book. Not built here: the row of the `swap` program's config
    /// still knows it.
    pub const SWAP_BASE_IN: u8 = 9;
    /// `swap_base_out`: an exact output, with the same accounts. Not built
    /// here.
    pub const SWAP_BASE_OUT: u8 = 11;
    /// `swap_base_in_v2`: an exact input, with eight accounts and none of
    /// the order book's.
    pub const SWAP_BASE_IN_V2: u8 = 16;
    /// `swap_base_out_v2`: an exact output, with the same eight.
    pub const SWAP_BASE_OUT_V2: u8 = 17;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The authority every pool on chain names is the program's own
    /// derivation, with the first nonce that gives one.
    #[test]
    fn the_authority_is_derived_from_its_seed_and_nonce() {
        assert_eq!(
            pda::find(&[seed::AUTHORITY], &PROGRAM),
            Some((AUTHORITY, AUTHORITY_NONCE as u8))
        );
        assert_eq!(
            pda::create(&[seed::AUTHORITY, &[AUTHORITY_NONCE as u8]], &PROGRAM),
            Some(AUTHORITY)
        );
        assert_eq!(authority(AUTHORITY_NONCE), Some(AUTHORITY));
    }

    /// Another nonce is another address, or none: never the constant.
    #[test]
    fn another_nonce_is_another_authority_or_none() {
        let mut others = 0;
        for nonce in 0..=255u64 {
            let derived = pda::create(&[seed::AUTHORITY, &[nonce as u8]], &PROGRAM);
            assert_eq!(authority(nonce), derived, "{nonce}");
            if nonce != AUTHORITY_NONCE {
                assert_ne!(derived, Some(AUTHORITY), "{nonce}");
                others += u32::from(derived.is_some());
            }
        }
        assert!(others > 0);
        // 255 gives the program no address: 254 is the first that does.
        assert_eq!(authority(255), None);
        // A nonce past one byte is no pool's here, though the program
        // would read its low byte.
        assert_eq!(authority(256), None);
        assert_eq!(authority(254 + 256), None);
        assert_eq!(authority(u64::MAX), None);
    }

    #[test]
    fn the_tags_are_the_programs() {
        assert_eq!(
            (
                instruction::SWAP_BASE_IN,
                instruction::SWAP_BASE_OUT,
                instruction::SWAP_BASE_IN_V2,
                instruction::SWAP_BASE_OUT_V2
            ),
            (9, 11, 16, 17)
        );
    }
}
