//! **The stake instruction**: eight accounts and one amount.
//!
//! ```text
//! 0 @0, amount: u64 @1
//! ```
//!
//! It carries no least output.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, ORCA, PROGRAM, STATE, VAULT, XORCA};

pub const AMOUNT_IN_AT: u16 = 1;

/// Where the state and the two mints are among the accounts.
pub const STATE_AT: usize = 5;
pub const ORCA_AT: usize = 6;
pub const XORCA_AT: usize = 4;

/// **A stake of `amount`**, by `trader`, from its account `orca` into its
/// account `xorca`.
pub fn stake(trader: Address, orca: Address, xorca: Address, amount: u64) -> Instruction {
    let write = |key| AccountMeta::new(key, false);
    let read = |key| AccountMeta::new_readonly(key, false);
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new(trader, true),
            write(VAULT),
            write(orca),
            write(xorca),
            write(XORCA),
            read(STATE),
            read(ORCA),
            read(TOKEN_PROGRAM),
        ],
        data: [&instruction::STAKE[..], &amount.to_le_bytes()].concat(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The amount and the pool's addresses are where the program reads
    /// them, and the trader signs.
    #[test]
    fn a_stake_is_laid_out_as_the_program_reads_it() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let ix = stake(key(1), key(2), key(3), 0x0102);
        assert_eq!(ix.data[..1], instruction::STAKE);
        let amount_at = usize::from(AMOUNT_IN_AT);
        assert_eq!(ix.data[amount_at..], 0x0102u64.to_le_bytes());
        assert_eq!((ix.accounts.len(), ix.accounts[0].is_signer), (8, true));
        let named = [STATE_AT, ORCA_AT, XORCA_AT].map(|at| ix.accounts[at].pubkey);
        assert_eq!(named, [STATE, ORCA, XORCA]);
    }
}
