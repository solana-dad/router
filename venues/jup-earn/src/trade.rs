//! **The three instructions**, each of two amounts.
//!
//! ```text
//! deposit_with_min_amount_out   @0, assets: u64 @8, least shares: u64 @16
//! redeem_with_min_amount_out    @0, shares: u64 @8, least assets: u64 @16
//! withdraw_with_max_shares_burn @0, assets: u64 @8, most shares:  u64 @16
//! ```

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction};
use dad_venue_juplend::program::{MARKET, MARKET_PROGRAM};

use crate::program::{instruction, ADMIN, PROGRAM};

pub const DATA_LEN: usize = 24;
pub const AMOUNT_AT: u16 = 8;
pub const LIMIT_AT: u16 = 16;

/// The accounts of a market, the same for every trader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fixed {
    pub lending: Address,
    pub mint: Address,
    pub share: Address,
    pub token_program: Address,
    pub reserve: Address,
    pub position: Address,
    pub rate_model: Address,
    pub rewards: Address,
}

/// What a swap does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The token lent, all of the amount.
    Deposit,
    /// The interest-bearing token given back, all of the amount.
    Redeem,
    /// The amount of the token taken back.
    Withdraw,
}

/// **`amount`, `way`, within `limit`**, by `trader`, from `source` into
/// `destination`; `vault` is where the lending market keeps the token.
pub fn swap(
    at: &Fixed,
    way: Way,
    trader: Address,
    [source, destination, vault]: [Address; 3],
    (amount, limit): (u64, u64),
) -> Instruction {
    let write = |key| AccountMeta::new(key, false);
    let read = |key| AccountMeta::new_readonly(key, false);
    let mut accounts = Vec::with_capacity(18);
    accounts.extend([
        AccountMeta::new(trader, true),
        write(source),
        write(destination),
    ]);
    let name = if way == Way::Deposit {
        accounts.extend([read(at.mint), read(ADMIN), write(at.lending)]);
        instruction::DEPOSIT
    } else {
        accounts.extend([read(ADMIN), write(at.lending), read(at.mint)]);
        match way {
            Way::Withdraw => instruction::WITHDRAW,
            _ => instruction::REDEEM,
        }
    };
    accounts.extend([
        write(at.share),
        write(at.reserve),
        write(at.position),
        read(at.rate_model),
        write(vault),
    ]);
    if way != Way::Deposit {
        // No claim account: the program's own address stands for none.
        accounts.push(read(PROGRAM));
    }
    accounts.extend([
        write(MARKET),
        read(MARKET_PROGRAM),
        read(at.rewards),
        read(at.token_program),
        read(ASSOCIATED_TOKEN_PROGRAM),
        read(SYSTEM_PROGRAM),
    ]);
    Instruction {
        program_id: PROGRAM,
        accounts,
        data: [&name[..], &amount.to_le_bytes(), &limit.to_le_bytes()].concat(),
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
        let at = Fixed {
            lending: key(1),
            mint: key(2),
            share: key(3),
            token_program: key(4),
            reserve: key(5),
            position: key(6),
            rate_model: key(7),
            rewards: key(8),
        };
        for (way, name, count) in [
            (Way::Deposit, instruction::DEPOSIT, 17),
            (Way::Redeem, instruction::REDEEM, 18),
            (Way::Withdraw, instruction::WITHDRAW, 18),
        ] {
            let ix = swap(
                &at,
                way,
                key(9),
                [key(10), key(11), key(12)],
                (0x0102, 0x0304),
            );
            let word = |at: u16| {
                let at = usize::from(at);
                u64::from_le_bytes(ix.data[at..at + 8].try_into().unwrap())
            };
            assert_eq!(ix.data[..8], name);
            assert_eq!((word(AMOUNT_AT), word(LIMIT_AT)), (0x0102, 0x0304));
            assert_eq!((ix.data.len(), ix.accounts.len()), (DATA_LEN, count));
            let signers = ix.accounts.iter().filter(|meta| meta.is_signer);
            assert_eq!(signers.map(|m| m.pubkey).collect::<Vec<_>>(), [key(9)]);
        }
    }
}
