//! **The two instructions**, each with its least output.
//!
//! ```text
//! kind: u8 @0, amount in: u64 @1, least amount out: u64 @9
//! ```
//!
//! The program holds a deposit to its least output before it mints the
//! referral's part of the fee: where there is one, the deposit is the
//! instruction that carries none.

use dad_token::address::SYSTEM_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::price::Way;
use crate::program::{instruction, CLOCK, STAKE_HISTORY, STAKE_PROGRAM};

pub const DATA_LEN: usize = 17;
pub const AMOUNT_IN_AT: u16 = 1;
pub const MIN_OUT_AT: u16 = 9;

/// The accounts a swap names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pool: Address,
    pub authority: Address,
    pub reserve: Address,
    pub mint: Address,
    pub fee_account: Address,
    pub token_program: Address,
    /// Signs; gives the lamports of a deposit and is paid a withdrawal's.
    pub trader: Address,
    /// The account of the pool's token: who a deposit pays, or what a
    /// withdrawal burns from.
    pub tokens: Address,
}

/// **A swap of `amount_in` for `min_out` at least**, or for whatever it
/// pays (`None`). A deposit names the account it pays as its own referrer,
/// as the program's own client does: the referral's part of the fee is the
/// trader's.
pub fn swap(
    program: Address,
    a: &Accounts,
    way: Way,
    amount_in: u64,
    min_out: Option<u64>,
) -> Instruction {
    let write = |key| AccountMeta::new(key, false);
    let read = |key| AccountMeta::new_readonly(key, false);
    let (kind, accounts) = match way {
        Way::Deposit => (
            match min_out {
                Some(_) => instruction::DEPOSIT,
                None => instruction::DEPOSIT_UNBOUND,
            },
            vec![
                write(a.pool),
                read(a.authority),
                write(a.reserve),
                AccountMeta::new(a.trader, true),
                write(a.tokens),
                write(a.fee_account),
                write(a.tokens),
                write(a.mint),
                read(SYSTEM_PROGRAM),
                read(a.token_program),
            ],
        ),
        Way::Withdraw => (
            match min_out {
                Some(_) => instruction::WITHDRAW,
                None => instruction::WITHDRAW_UNBOUND,
            },
            vec![
                write(a.pool),
                read(a.authority),
                AccountMeta::new(a.trader, true),
                write(a.tokens),
                write(a.reserve),
                write(a.trader),
                write(a.fee_account),
                write(a.mint),
                read(CLOCK),
                read(STAKE_HISTORY),
                read(STAKE_PROGRAM),
                read(a.token_program),
            ],
        ),
    };
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend(kind);
    data.extend(amount_in.to_le_bytes());
    if let Some(min_out) = min_out {
        data.extend(min_out.to_le_bytes());
    }
    Instruction {
        program_id: program,
        accounts,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The amounts are where a route writes them, and the accounts the
    /// program counts.
    #[test]
    fn the_amounts_are_where_the_program_reads_them() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let accounts = Accounts {
            pool: key(1),
            authority: key(2),
            reserve: key(3),
            mint: key(4),
            fee_account: key(5),
            token_program: key(6),
            trader: key(7),
            tokens: key(8),
        };
        for (way, kind, count, signer) in [(Way::Deposit, 25, 10, 3), (Way::Withdraw, 26, 12, 2)] {
            let ix = swap(key(9), &accounts, way, 0x0102, Some(0x0304));
            assert_eq!((ix.data[0], ix.data.len()), (kind, DATA_LEN));
            let word = |at: u16| {
                let at = usize::from(at);
                u64::from_le_bytes(ix.data[at..at + 8].try_into().unwrap())
            };
            assert_eq!((word(AMOUNT_IN_AT), word(MIN_OUT_AT)), (0x0102, 0x0304));
            assert_eq!(ix.accounts.len(), count);
            let signers: Vec<usize> = (0..count).filter(|at| ix.accounts[*at].is_signer).collect();
            assert_eq!(signers, [signer]);
            // With no least output: another kind, and the same but for it.
            let open = swap(key(9), &accounts, way, 0x0102, None);
            assert_eq!(open.data[0], if kind == 25 { 14 } else { 16 });
            assert_eq!(open.data[1..], ix.data[1..usize::from(MIN_OUT_AT)]);
            assert_eq!(open.accounts, ix.accounts);
        }
    }
}
