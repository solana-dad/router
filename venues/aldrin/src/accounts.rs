//! **The pool account**: 441 bytes, the names a swap needs and its fees.
//! The reserves are its two vaults' balances.

use dad_venue::Address;
use dad_venue_fluxbeam::accounts::{Fees, Fraction};

/// `sha256("account:Pool")[..8]`.
pub const DISCRIMINATOR: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];

/// A pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub pool_mint: Address,
    pub base_vault: Address,
    pub base_mint: Address,
    pub quote_vault: Address,
    pub quote_mint: Address,
    /// The authority of the two vaults and of the pool mint.
    pub signer: Address,
    /// Where the owner's fee is minted, in pool tokens.
    pub fee_account: Address,
    pub fees: Fees,
}

impl PoolState {
    pub const LEN: usize = 441;
    pub const BASE_MINT_AT: usize = 104;
    pub const QUOTE_MINT_AT: usize = 168;

    /// The pool in `data`: `None` for bytes that are not one.
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        if data.len() != Self::LEN || !data.starts_with(&DISCRIMINATOR) {
            return None;
        }
        let key = |at: usize| -> Option<Address> {
            let bytes: [u8; 32] = data.get(at..at + 32)?.try_into().ok()?;
            Some(Address::new_from_array(bytes))
        };
        let fraction = |at: usize| -> Option<Fraction> {
            let word = |at: usize| Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?));
            Some(Fraction {
                numerator: word(at)?,
                denominator: word(at + 8)?,
            })
        };
        Some(PoolState {
            pool_mint: key(40)?,
            base_vault: key(72)?,
            base_mint: key(Self::BASE_MINT_AT)?,
            quote_vault: key(136)?,
            quote_mint: key(Self::QUOTE_MINT_AT)?,
            signer: key(200)?,
            fee_account: key(361)?,
            fees: Fees {
                trade: fraction(393)?,
                owner_trade: fraction(409)?,
                owner_withdraw: fraction(425)?,
                host: Fraction {
                    numerator: 0,
                    denominator: 0,
                },
            },
        })
    }
}
