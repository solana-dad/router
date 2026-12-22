//! **A swap, as the program's instruction**: `TransferWrappedThenMint`
//! deposits, `BurnThenClaimWrapped` withdraws. Each takes one amount: no
//! minimum.

use dad_token::address::{SYSTEM_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PROGRAM, RENT};

/// Which way a swap goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// SOL in, the pool's token out.
    Deposit,
    /// The pool's token in, SOL out.
    Withdraw,
}

/// The length of the instruction's data: a byte, an amount.
pub const DATA_LEN: usize = 9;
/// Where the amount sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 1;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pool: Address,
    pub mint: Address,
    pub bridge: Address,
    /// The trader: the only signer.
    pub trader: Address,
    /// The trader's account of the input, and the one paid the output.
    pub source: Address,
    pub destination: Address,
}

/// The swap of exactly `amount` that `way` says.
pub fn swap(a: &Accounts, way: Way, amount: u64) -> Instruction {
    let read = |key| AccountMeta::new_readonly(key, false);
    let write = |key| AccountMeta::new(key, false);
    let mut accounts = vec![
        write(a.mint),
        write(a.destination),
        write(a.pool),
        write(a.source),
    ];
    let tag = match way {
        Way::Deposit => {
            accounts.extend([
                write(a.bridge),
                AccountMeta::new_readonly(a.trader, true),
                read(WRAPPED_SOL_MINT),
                read(TOKEN_PROGRAM),
                read(SYSTEM_PROGRAM),
            ]);
            instruction::DEPOSIT
        }
        Way::Withdraw => {
            accounts.extend([
                AccountMeta::new_readonly(a.trader, true),
                read(RENT),
                read(TOKEN_PROGRAM),
            ]);
            instruction::WITHDRAW
        }
    };
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&tag);
    data.extend_from_slice(&amount.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data is a byte and the amount; the trader is the only signer,
    /// and the pool, its mint and the two token accounts are written.
    #[test]
    fn the_data_is_a_byte_and_an_amount() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let accounts = Accounts {
            pool: key(1),
            mint: key(2),
            bridge: key(3),
            trader: key(4),
            source: key(5),
            destination: key(6),
        };
        for (way, tag, signer, written) in [
            (Way::Deposit, 2, 5, vec![0, 1, 2, 3, 4]),
            (Way::Withdraw, 6, 4, vec![0, 1, 2, 3]),
        ] {
            let ix = swap(&accounts, way, 0x0102_0304_0506_0708);
            assert_eq!((ix.data.len(), ix.data[0]), (DATA_LEN, tag));
            assert_eq!(
                ix.data[usize::from(AMOUNT_IN_AT)..],
                0x0102_0304_0506_0708u64.to_le_bytes()
            );
            let places = |of: fn(&AccountMeta) -> bool| -> Vec<usize> {
                (0..ix.accounts.len())
                    .filter(|i| of(&ix.accounts[*i]))
                    .collect()
            };
            assert_eq!(places(|meta| meta.is_signer), [signer]);
            assert_eq!(places(|meta| meta.is_writable), written);
        }
    }
}
