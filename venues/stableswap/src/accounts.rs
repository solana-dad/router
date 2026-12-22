//! **The program's accounts**, decoded from their bytes: the pair (its two
//! mints and the fee each way) and the exchange (whether it is frozen, the
//! fees it holds).

use dad_venue::Address;

/// The pair account's Anchor discriminator.
pub const PREFIX: [u8; 8] = [229, 212, 222, 222, 191, 128, 176, 235];
/// The exchange account's Anchor discriminator.
pub const EXCHANGE_PREFIX: [u8; 8] = [227, 194, 255, 253, 114, 95, 0, 25];

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

fn i16_at(d: &[u8], at: usize) -> Option<i16> {
    Some(i16::from_le_bytes(
        d.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

/// A pair's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairState {
    pub mint_x: Address,
    pub mint_y: Address,
    /// What a swap of X for Y leaves with the exchange, in basis points
    /// of its amount. The exchange's keeper writes both every few minutes,
    /// a number below nothing among them; the program swaps at none
    /// of those.
    pub x_to_y_bps: i16,
    pub y_to_x_bps: i16,
    /// The bump of the pair's address.
    pub bump: u8,
}

impl PairState {
    pub const LEN: usize = 85;
    pub const MINT_X_AT: usize = 8;
    pub const MINT_Y_AT: usize = 40;
    pub const X_TO_Y_AT: usize = 72;
    pub const Y_TO_X_AT: usize = 74;

    /// The pair an account's bytes say. `None` where they are no pair.
    pub fn decode(d: &[u8]) -> Option<PairState> {
        if d.len() != PairState::LEN || !d.starts_with(&PREFIX) {
            return None;
        }
        Some(PairState {
            mint_x: key_at(d, PairState::MINT_X_AT)?,
            mint_y: key_at(d, PairState::MINT_Y_AT)?,
            x_to_y_bps: i16_at(d, PairState::X_TO_Y_AT)?,
            y_to_x_bps: i16_at(d, PairState::Y_TO_X_AT)?,
            bump: *d.get(84)?,
        })
    }
}

/// The exchange's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exchange {
    /// The exchange's admin has stopped every swap.
    pub frozen: bool,
    /// The fees taken and not swept, of every token in one number.
    pub fee_balance: u64,
}

impl Exchange {
    pub const LEN: usize = 82;
    pub const FROZEN_AT: usize = 40;
    pub const FEE_BALANCE_AT: usize = 73;

    /// The exchange an account's bytes say. `None` where they are none.
    pub fn decode(d: &[u8]) -> Option<Exchange> {
        if d.len() != Exchange::LEN || !d.starts_with(&EXCHANGE_PREFIX) {
            return None;
        }
        let fees = d.get(Exchange::FEE_BALANCE_AT..Exchange::FEE_BALANCE_AT + 8)?;
        Some(Exchange {
            frozen: match d.get(Exchange::FROZEN_AT)? {
                0 => false,
                1 => true,
                _ => return None,
            },
            fee_balance: u64::from_le_bytes(fees.try_into().ok()?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pair reads its fields where the IDL puts them, a fee below
    /// nothing as one.
    #[test]
    fn a_pair_reads_its_fields() {
        let mut d = vec![0u8; PairState::LEN];
        d[..8].copy_from_slice(&PREFIX);
        d[8..40].fill(3);
        d[40..72].fill(4);
        d[72..74].copy_from_slice(&(-3i16).to_le_bytes());
        d[74..76].copy_from_slice(&12i16.to_le_bytes());
        d[84] = 252;
        let pair = PairState::decode(&d).unwrap();
        assert_eq!(pair.mint_x, Address::new_from_array([3; 32]));
        assert_eq!(pair.mint_y, Address::new_from_array([4; 32]));
        assert_eq!((pair.x_to_y_bps, pair.y_to_x_bps, pair.bump), (-3, 12, 252));
        assert!(PairState::decode(&d[..84]).is_none());
        d[0] ^= 1;
        assert!(PairState::decode(&d).is_none());
    }

    /// The exchange reads its flag and its fees; a flag that is no flag is
    /// no exchange.
    #[test]
    fn the_exchange_reads_its_fields() {
        let mut d = vec![0u8; Exchange::LEN];
        d[..8].copy_from_slice(&EXCHANGE_PREFIX);
        d[Exchange::FEE_BALANCE_AT..Exchange::FEE_BALANCE_AT + 8]
            .copy_from_slice(&659_064u64.to_le_bytes());
        let read = |frozen, fee_balance| {
            Some(Exchange {
                frozen,
                fee_balance,
            })
        };
        assert_eq!(Exchange::decode(&d), read(false, 659_064));
        d[Exchange::FROZEN_AT] = 1;
        assert_eq!(Exchange::decode(&d), read(true, 659_064));
        d[Exchange::FROZEN_AT] = 2;
        assert_eq!(Exchange::decode(&d), None);
    }
}
