//! **A swap, as the program's instruction**: the input or the output
//! pinned. After the swap's own accounts come, for each token, the program
//! that values it and what that one reads, then the pricing program and its
//! slab.

use dad_venue::{AccountMeta, Address, Instruction, Mode};

use crate::program::{
    instruction, Calculator, LIST, PRICING, PROGRAM, SLAB, SOL_CALCULATOR, STATE,
};

/// The length of the instruction's data: its first byte, how many accounts
/// value each token, the places of the two in the list, two amounts.
pub const DATA_LEN: usize = 27;
/// Where the limit sits: the least output, or the most input.
pub const LIMIT_AT: u16 = 11;
/// Where the pinned amount sits: the input, what a route's step patches,
/// or the output.
pub const AMOUNT_AT: u16 = 19;

/// INF's place: it is not of the list.
const NO_PLACE: u32 = u32::MAX;

/// **Who values a token**, and where it is in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Valued {
    Sol {
        place: u32,
    },
    Staked {
        place: u32,
        calculator: &'static Calculator,
        pool: Address,
    },
    /// INF: the program itself.
    Share,
}

impl Valued {
    fn place(&self) -> u32 {
        match self {
            Valued::Sol { place } | Valued::Staked { place, .. } => *place,
            Valued::Share => NO_PLACE,
        }
    }

    /// The accounts that value it, the program first. INF asks for one the
    /// program does not look at: one the swap names already.
    fn accounts(&self) -> Vec<Address> {
        match self {
            Valued::Sol { .. } => vec![SOL_CALCULATOR],
            Valued::Staked {
                calculator, pool, ..
            } => vec![
                calculator.program,
                calculator.state,
                *pool,
                calculator.pools,
                calculator.pools_data,
            ],
            Valued::Share => vec![PRICING],
        }
    }
}

/// One side of a swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct End {
    pub mint: Address,
    pub token_program: Address,
    /// The token account of who pays, or of who is paid.
    pub account: Address,
    /// Where the pool holds it; INF's own mint, which it mints and burns.
    pub reserve: Address,
    pub valued: Valued,
}

/// The swap that pins `amount` as `mode` says, for `limit` at least or at
/// most. `trader` is the only signer.
pub fn swap(
    trader: &Address,
    input: &End,
    output: &End,
    mode: Mode,
    amount: u64,
    limit: u64,
) -> Instruction {
    let values = [input.valued.accounts(), output.valued.accounts()];
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(match mode {
        Mode::ExactIn => &instruction::SWAP_EXACT_IN,
        Mode::ExactOut => &instruction::SWAP_EXACT_OUT,
    });
    data.extend(values.each_ref().map(|accounts| accounts.len() as u8));
    data.extend_from_slice(&input.valued.place().to_le_bytes());
    data.extend_from_slice(&output.valued.place().to_le_bytes());
    data.extend_from_slice(&limit.to_le_bytes());
    data.extend_from_slice(&amount.to_le_bytes());

    let write = |key| AccountMeta::new(key, false);
    let read = |key| AccountMeta::new_readonly(key, false);
    let mut accounts = vec![
        AccountMeta::new_readonly(*trader, true),
        read(input.mint),
        read(output.mint),
        write(input.account),
        write(output.account),
        read(input.token_program),
        read(output.token_program),
        write(STATE),
        write(LIST),
        write(input.reserve),
        write(output.reserve),
    ];
    accounts.extend(values.into_iter().flatten().map(read));
    accounts.extend([read(PRICING), read(SLAB)]);
    Instruction {
        program_id: PROGRAM,
        accounts,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::CALCULATORS;

    /// The data says how many accounts value each token, and the two
    /// amounts are where the constants say; the trader alone signs.
    #[test]
    fn the_data_says_how_many_accounts_value_each_token() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let end = |n: u8, valued| End {
            mint: key(n),
            token_program: key(n + 1),
            account: key(n + 2),
            reserve: key(n + 3),
            valued,
        };
        let staked = Valued::Staked {
            place: 7,
            calculator: &CALCULATORS[1],
            pool: key(40),
        };
        for (mode, valued, tag, counts, places, len) in [
            (
                Mode::ExactIn,
                [staked, Valued::Sol { place: 1 }],
                23u8,
                [5u8, 1],
                [7, 1],
                19,
            ),
            (
                Mode::ExactOut,
                [Valued::Sol { place: 1 }, Valued::Share],
                24,
                [1, 1],
                [1, u32::MAX],
                15,
            ),
        ] {
            let (input, output) = (end(10, valued[0]), end(20, valued[1]));
            let ix = swap(&key(1), &input, &output, mode, 0x0102_0304, 0x1112_1314);
            assert_eq!(ix.data.len(), DATA_LEN);
            assert_eq!((ix.data[0], &ix.data[1..3]), (tag, &counts[..]));
            let place = |at: usize| u32::from_le_bytes(ix.data[at..at + 4].try_into().unwrap());
            assert_eq!([place(3), place(7)], places);
            let word = |at: u16| {
                let at = usize::from(at);
                u64::from_le_bytes(ix.data[at..at + 8].try_into().unwrap())
            };
            assert_eq!(
                (word(AMOUNT_AT), word(LIMIT_AT)),
                (0x0102_0304, 0x1112_1314)
            );
            assert_eq!(ix.accounts.len(), len);
            let signers = ix.accounts.iter().filter(|meta| meta.is_signer).count();
            assert!(signers == 1 && ix.accounts[0].is_signer);
        }
    }
}
