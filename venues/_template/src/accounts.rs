//! **The pool account**, decoded from its bytes: what a swap reads of it.
//!
//! The made-up program's pool is one account of [`PoolState::LEN`] bytes:
//! an eight-byte discriminator, the two mints, the two vaults, the fee as
//! a fraction, the status and the bump of the vaults' authority. The
//! reserves are the vaults' balances.
//!
//! Template: write the venue's layout here, every offset a constant, and
//! read it with `get`: a decoder never panics, on any bytes (the gate
//! fuzzes none of it for you; the module's tests feed it short and
//! arbitrary bytes).

use dad_venue::Address;

/// The first eight bytes of a pool's account. Template: an Anchor
/// account's is the first eight bytes of `sha256("account:<Name>")`.
pub const DISCRIMINATOR: [u8; 8] = [0x70, 0x6f, 0x6f, 0x6c, 0x00, 0x00, 0x00, 0x00];

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// What a pool's status lets it do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// It swaps.
    Trading,
    /// Its authority paused it: the program refuses every swap.
    Paused,
}

impl Status {
    /// The status the program writes as `byte`, or `None` for one it does
    /// not have.
    pub const fn of(byte: u8) -> Option<Status> {
        match byte {
            0 => Some(Status::Trading),
            1 => Some(Status::Paused),
            _ => None,
        }
    }
}

/// A pool's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub base_mint: Address,
    pub quote_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    /// The fee a swap is charged on its input: `fee_numerator` over
    /// `fee_denominator`.
    pub fee_numerator: u64,
    pub fee_denominator: u64,
    /// The byte of the status, as written: [`Status::of`] reads it.
    pub status: u8,
    /// The bump of the vaults' authority ([`crate::program::authority`]).
    pub bump: u8,
}

impl PoolState {
    pub const BASE_MINT_AT: usize = 8;
    pub const QUOTE_MINT_AT: usize = 40;
    pub const BASE_VAULT_AT: usize = 72;
    pub const QUOTE_VAULT_AT: usize = 104;
    pub const FEE_NUMERATOR_AT: usize = 136;
    pub const FEE_DENOMINATOR_AT: usize = 144;
    pub const STATUS_AT: usize = 152;
    pub const BUMP_AT: usize = 153;
    /// The length of every pool's account.
    pub const LEN: usize = 154;

    /// The pool in `data`, or `None` for bytes that are not a pool's: of
    /// another length or another discriminator.
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        if data.len() != Self::LEN || data.get(..8)? != DISCRIMINATOR {
            return None;
        }
        Some(PoolState {
            base_mint: key_at(data, Self::BASE_MINT_AT)?,
            quote_mint: key_at(data, Self::QUOTE_MINT_AT)?,
            base_vault: key_at(data, Self::BASE_VAULT_AT)?,
            quote_vault: key_at(data, Self::QUOTE_VAULT_AT)?,
            fee_numerator: u64_at(data, Self::FEE_NUMERATOR_AT)?,
            fee_denominator: u64_at(data, Self::FEE_DENOMINATOR_AT)?,
            status: *data.get(Self::STATUS_AT)?,
            bump: *data.get(Self::BUMP_AT)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No length and no byte makes the decoder panic, and only a pool's
    /// length with its discriminator decodes.
    #[test]
    fn any_bytes_decode_or_are_refused_without_a_panic() {
        let mut pool = vec![0u8; PoolState::LEN];
        pool[..8].copy_from_slice(&DISCRIMINATOR);
        assert!(PoolState::decode(&pool).is_some());
        for len in 0..PoolState::LEN + 9 {
            let bytes: Vec<u8> = (0..len).map(|i| i as u8).collect();
            assert_eq!(PoolState::decode(&bytes), None, "{len}");
        }
        for at in 0..8 {
            let mut other = pool.clone();
            other[at] ^= 1;
            assert_eq!(PoolState::decode(&other), None, "{at}");
        }
    }
}
