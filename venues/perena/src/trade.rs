//! **A swap, as the program's instruction**: the input or the output
//! pinned, the same eleven accounts either way. The instruction names the
//! two coins by their places in the pool.

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction, Mode};

use crate::program::{instruction, CONFIG, PROGRAM};

/// The length of the instruction's data: the discriminator, the places of
/// the two coins, two amounts.
pub const DATA_LEN: usize = 26;
/// Where the pinned amount sits in the data: the input, what a route's
/// step patches, or the output.
pub const AMOUNT_AT: u16 = 10;
/// Where the limit sits: the least output, or the most input.
pub const LIMIT_AT: u16 = 18;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pool: Address,
    /// The places in the pool of the coins that go in and out.
    pub places: [u8; 2],
    pub mint_in: Address,
    pub mint_out: Address,
    /// The trader: the only signer.
    pub trader: Address,
    /// The trader's account of the input, and the one paid the output.
    pub source: Address,
    pub destination: Address,
    pub vault_in: Address,
    pub vault_out: Address,
}

/// The swap that pins `amount` as `mode` says, for `limit` at least or at
/// most.
pub fn swap(a: &Accounts, mode: Mode, amount: u64, limit: u64) -> Instruction {
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(match mode {
        Mode::ExactIn => &instruction::SWAP_EXACT_IN,
        Mode::ExactOut => &instruction::SWAP_EXACT_OUT,
    });
    data.extend_from_slice(&a.places);
    data.extend_from_slice(&amount.to_le_bytes());
    data.extend_from_slice(&limit.to_le_bytes());
    let write = |key| AccountMeta::new(key, false);
    let read = |key| AccountMeta::new_readonly(key, false);
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            write(a.pool),
            // The program asks for both mints writable.
            write(a.mint_in),
            write(a.mint_out),
            write(a.source),
            write(a.destination),
            write(a.vault_in),
            write(a.vault_out),
            read(CONFIG),
            AccountMeta::new(a.trader, true),
            read(TOKEN_PROGRAM),
            read(TOKEN_2022_PROGRAM),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data is the discriminator, the places and the two amounts where
    /// the constants say; the trader alone signs.
    #[test]
    fn the_data_is_a_discriminator_two_places_and_two_amounts() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let accounts = Accounts {
            pool: key(1),
            places: [1, 0],
            mint_in: key(2),
            mint_out: key(3),
            trader: key(4),
            source: key(5),
            destination: key(6),
            vault_in: key(7),
            vault_out: key(8),
        };
        for (mode, tag) in [
            (Mode::ExactIn, instruction::SWAP_EXACT_IN),
            (Mode::ExactOut, instruction::SWAP_EXACT_OUT),
        ] {
            let ix = swap(
                &accounts,
                mode,
                0x0102_0304_0506_0708,
                0x1112_1314_1516_1718,
            );
            assert_eq!(ix.data.len(), DATA_LEN);
            assert_eq!(ix.data[..8], tag);
            assert_eq!(ix.data[8..10], [1, 0]);
            let (amount, limit) = (usize::from(AMOUNT_AT), usize::from(LIMIT_AT));
            assert_eq!(
                ix.data[amount..amount + 8],
                0x0102_0304_0506_0708u64.to_le_bytes()
            );
            assert_eq!(
                ix.data[limit..limit + 8],
                0x1112_1314_1516_1718u64.to_le_bytes()
            );
            let signers: Vec<usize> = (0..11).filter(|i| ix.accounts[*i].is_signer).collect();
            assert_eq!(signers, [8]);
        }
    }
}
