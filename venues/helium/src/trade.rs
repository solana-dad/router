//! **The redemption instruction**: ten accounts and two amounts.
//!
//! ```text
//! redeem_v0 @0, amount: u64 @8, expected_output_amount: u64 @16
//! ```
//!
//! The program reads the second amount and compares nothing with it.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, BREAKER_PROGRAM, PROGRAM};

pub const AMOUNT_IN_AT: u16 = 8;

/// Where the treasury's management and the two mints are among the
/// accounts.
pub const TREASURY_AT: usize = 0;
pub const MINT_AT: usize = 1;
pub const SUPPLY_MINT_AT: usize = 2;

/// The accounts of a treasury's redemptions, the same for every trader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fixed {
    pub treasury: Address,
    pub mint: Address,
    pub supply_mint: Address,
    pub holding: Address,
    pub breaker: Address,
}

/// **`amount` redeemed** by `owner`, from its account `from`, paid into
/// `to`. `least` goes where the program ignores it.
pub fn redeem(
    at: &Fixed,
    owner: Address,
    from: Address,
    to: Address,
    (amount, least): (u64, u64),
) -> Instruction {
    let write = |key| AccountMeta::new(key, false);
    let read = |key| AccountMeta::new_readonly(key, false);
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            read(at.treasury),
            read(at.mint),
            write(at.supply_mint),
            write(at.holding),
            write(at.breaker),
            write(from),
            write(to),
            AccountMeta::new_readonly(owner, true),
            read(BREAKER_PROGRAM),
            read(TOKEN_PROGRAM),
        ],
        data: [
            &instruction::REDEEM[..],
            &amount.to_le_bytes(),
            &least.to_le_bytes(),
        ]
        .concat(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The amounts and the pool's addresses are where the program reads
    /// them, and the trader signs.
    #[test]
    fn a_redemption_is_laid_out_as_the_program_reads_it() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let at = Fixed {
            treasury: key(1),
            mint: key(2),
            supply_mint: key(3),
            holding: key(4),
            breaker: key(5),
        };
        let ix = redeem(&at, key(6), key(7), key(8), (0x0102, 0x0304));
        assert_eq!(ix.data[..8], instruction::REDEEM);
        let amount_at = usize::from(AMOUNT_IN_AT);
        assert_eq!(ix.data[amount_at..amount_at + 8], 0x0102u64.to_le_bytes());
        assert_eq!(ix.data[amount_at + 8..], 0x0304u64.to_le_bytes());
        let signers: Vec<_> = (ix.accounts.iter().filter(|a| a.is_signer))
            .map(|a| a.pubkey)
            .collect();
        assert_eq!((ix.accounts.len(), signers), (10, vec![key(6)]));
        let named = [TREASURY_AT, MINT_AT, SUPPLY_MINT_AT].map(|at| ix.accounts[at].pubkey);
        assert_eq!(named, [key(1), key(2), key(3)]);
    }
}
