//! **A trade, as the program's instruction**: `deposit` wraps, `withdraw`
//! unwraps. Both name the same seven accounts in the same order, and take
//! one amount: no minimum.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::price::Way;
use crate::program::{instruction, PROGRAM};

/// The length of the instruction's data: the discriminator, an amount.
pub const DATA_LEN: usize = 16;
/// Where the amount sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;

/// The accounts of a trade, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub wrapper: Address,
    /// The wrapped token.
    pub wrapped: Address,
    /// The wrapper's account of the underlying token.
    pub vault: Address,
    /// The trader: the only signer.
    pub trader: Address,
    /// The trader's own accounts of the underlying and the wrapped token.
    pub trader_underlying: Address,
    pub trader_wrapped: Address,
}

/// The trade of exactly `amount` that `way` says.
pub fn trade(a: &Accounts, way: Way, amount: u64) -> Instruction {
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(match way {
        Way::Wrap => &instruction::DEPOSIT,
        Way::Unwrap => &instruction::WITHDRAW,
    });
    data.extend_from_slice(&amount.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new_readonly(a.wrapper, false),
            AccountMeta::new(a.wrapped, false),
            AccountMeta::new(a.vault, false),
            AccountMeta::new_readonly(a.trader, true),
            AccountMeta::new(a.trader_underlying, false),
            AccountMeta::new(a.trader_wrapped, false),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data is the discriminator and the amount; seven accounts, the
    /// trader the only signer, the wrapper only read.
    #[test]
    fn the_data_is_a_discriminator_and_an_amount() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let accounts = Accounts {
            wrapper: key(1),
            wrapped: key(2),
            vault: key(3),
            trader: key(4),
            trader_underlying: key(5),
            trader_wrapped: key(6),
        };
        for (way, tag) in [
            (Way::Wrap, instruction::DEPOSIT),
            (Way::Unwrap, instruction::WITHDRAW),
        ] {
            let ix = trade(&accounts, way, 0x0102_0304_0506_0708);
            assert_eq!(ix.data.len(), DATA_LEN);
            assert_eq!(ix.data[..8], tag);
            assert_eq!(
                ix.data[usize::from(AMOUNT_IN_AT)..],
                0x0102_0304_0506_0708u64.to_le_bytes()
            );
            let signers: Vec<usize> = (0..7).filter(|i| ix.accounts[*i].is_signer).collect();
            assert_eq!(signers, [3]);
            assert!(!ix.accounts[0].is_writable);
        }
    }
}
