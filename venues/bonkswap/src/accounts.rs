//! **The pool account**: what a swap reads of it. Its reserves are its own
//! numbers, not its vaults' balances, which also hold fees not collected.

use dad_venue::Address;

/// `sha256("account:Pool")[..8]`.
pub const DISCRIMINATOR: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];

/// The fees of a pool, in parts of 10¹² of what a swap releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fees {
    pub lp: u128,
    pub buyback: u128,
    pub project: u128,
    /// The referrer's share: the trader's own, by the legs of this crate.
    pub referral: u128,
}

/// A pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub mint_x: Address,
    pub mint_y: Address,
    pub vault_x: Address,
    pub vault_y: Address,
    pub reserve_x: u64,
    pub reserve_y: u64,
    /// The product of the reserves.
    pub k: u128,
    pub fees: Fees,
}

impl PoolState {
    pub const LEN: usize = 417;
    pub const MINT_X_AT: usize = 8;
    pub const MINT_Y_AT: usize = 40;

    /// The pool in `data`: `None` for bytes that are not one.
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        if data.len() != Self::LEN || !data.starts_with(&DISCRIMINATOR) {
            return None;
        }
        let key = |at: usize| -> Option<Address> {
            let bytes: [u8; 32] = data.get(at..at + 32)?.try_into().ok()?;
            Some(Address::new_from_array(bytes))
        };
        let word = |at: usize| -> Option<u64> {
            Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?))
        };
        let wide = |at: usize| -> Option<u128> {
            Some(u128::from_le_bytes(data.get(at..at + 16)?.try_into().ok()?))
        };
        Some(PoolState {
            mint_x: key(Self::MINT_X_AT)?,
            mint_y: key(Self::MINT_Y_AT)?,
            vault_x: key(72)?,
            vault_y: key(104)?,
            reserve_x: word(200)?,
            reserve_y: word(208)?,
            k: wide(312)?,
            fees: Fees {
                lp: wide(344)?,
                buyback: wide(360)?,
                project: wide(376)?,
                referral: wide(392)?,
            },
        })
    }
}
