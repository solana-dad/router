//! **The two instructions**, laid out alike.
//!
//! ```text
//! discriminator @0, tokens: u64 @8, 1 @16, limit in lamports: u64 @17
//! ```
//!
//! The limit is optional in both; a leg always writes it: a sale's least
//! output, a purchase's most input.

use dad_token::address::{
    ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT,
};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::price::Way;
use crate::program::{instruction, PROGRAM};

pub const DATA_LEN: usize = 25;
pub const TOKENS_AT: u16 = 8;
/// Where the data says that a limit follows, and the limit.
pub const LIMITED_AT: u8 = 16;
pub const LIMIT_AT: u16 = 17;

const CLOCK: Address = Address::from_str_const("SysvarC1ock11111111111111111111111111111111");

/// The accounts a swap names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub entry: Address,
    pub pool: Address,
    pub mint: Address,
    pub stake_pool: Address,
    /// The pool's: its account of the token, its SOL, the count of its
    /// tokens, and the account of wrapped SOL a purchase goes through.
    pub holding: Address,
    pub sol_vault: Address,
    pub inventory: Address,
    pub buffer: Address,
    pub fee_account: Address,
    pub trader: Address,
    /// The accounts the swap takes from and pays into.
    pub source: Address,
    pub destination: Address,
}

/// **A swap of `tokens`**, `way`, within `limit` lamports.
pub fn swap(a: &Accounts, way: Way, tokens: u64, limit: u64) -> Instruction {
    let write = |key| AccountMeta::new(key, false);
    let read = |key| AccountMeta::new_readonly(key, false);
    let mut accounts = vec![
        write(a.pool),
        write(a.holding),
        AccountMeta::new(a.trader, true),
        write(a.source),
        write(a.destination),
        read(a.mint),
    ];
    let name = match way {
        Way::Sale => {
            accounts.extend([
                read(a.stake_pool),
                write(a.entry),
                write(a.sol_vault),
                write(a.fee_account),
                write(a.inventory),
                read(TOKEN_PROGRAM),
                read(SYSTEM_PROGRAM),
            ]);
            instruction::SELL
        }
        Way::Purchase => {
            accounts.extend([
                read(WRAPPED_SOL_MINT),
                read(a.stake_pool),
                write(a.entry),
                write(a.sol_vault),
                write(a.fee_account),
                write(a.buffer),
                write(a.inventory),
                read(TOKEN_PROGRAM),
                read(ASSOCIATED_TOKEN_PROGRAM),
                read(SYSTEM_PROGRAM),
                read(CLOCK),
            ]);
            instruction::BUY
        }
    };
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend(name);
    data.extend(tokens.to_le_bytes());
    data.push(1);
    data.extend(limit.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The amounts are where the program reads them, and only the trader
    /// signs.
    #[test]
    fn the_amounts_are_where_the_program_reads_them() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let accounts = Accounts {
            entry: key(1),
            pool: key(2),
            mint: key(3),
            stake_pool: key(4),
            holding: key(5),
            sol_vault: key(6),
            inventory: key(7),
            buffer: key(8),
            fee_account: key(9),
            trader: key(10),
            source: key(11),
            destination: key(12),
        };
        for (way, name, count) in [
            (Way::Sale, instruction::SELL, 13),
            (Way::Purchase, instruction::BUY, 17),
        ] {
            let ix = swap(&accounts, way, 0x0102, 0x0304);
            let word = |at: u16| {
                let at = usize::from(at);
                u64::from_le_bytes(ix.data[at..at + 8].try_into().unwrap())
            };
            assert_eq!(ix.data[..8], name);
            assert_eq!((word(TOKENS_AT), word(LIMIT_AT)), (0x0102, 0x0304));
            assert_eq!(ix.data[usize::from(LIMITED_AT)], 1);
            assert_eq!((ix.data.len(), ix.accounts.len()), (DATA_LEN, count));
            let signers = ix.accounts.iter().filter(|meta| meta.is_signer);
            assert_eq!(signers.map(|m| m.pubkey).collect::<Vec<_>>(), [key(10)]);
        }
    }
}
