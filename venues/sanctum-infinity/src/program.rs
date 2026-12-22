//! **The programs' addresses, the pool's own accounts and the first byte of
//! each instruction.** One pool: the program makes no other.

use dad_venue::{Address, Image};

/// The program that holds the pool.
pub const PROGRAM: Address =
    Address::from_str_const("5ocnV1qiCgaQR8Jb8xWnVbApfaygJ8tNoZfgPwsgx9kx");
/// The list of the tokens the pool holds: what names the pool here, and to
/// the other routers.
pub const LIST: Address = Address::from_str_const("Gb7m4daakbVbrFLR33FKMDVMHAprRZ66CSYt4bpFwUgS");
/// The pool's state, which owns its reserves and mints INF.
pub const STATE: Address = Address::from_str_const("AYhux5gJzCoeoc1PoJ1VxwPDe22RwcvpHviLDD1oCGvW");
/// INF, the pool's own token.
pub const INF: Address = Address::from_str_const("5oVNBeEEQvYi1cX3ir8Dx5n1P7pdxydbGF2X4TxVusJm");

/// Where the pool holds its wrapped SOL: the state's token account of it.
pub const SOL_RESERVE: Address =
    Address::from_str_const("F2AETMoKjZgb3965ee9DiSriVmFDMA9Uf1ebuWuVzjUu");

/// The program that prices a swap, and the slab its fees are in.
pub const PRICING: Address = Address::from_str_const("s1b6NRXj6ygNu1QMKXh2H9LUR2aPApAAm1UQ2DjdhNV");
pub const SLAB: Address = Address::from_str_const("4T9YzXnmQFMyYi2nrxyXjhtUANavmCkxGCsU3GKaNjwT");

/// The program that says what wrapped SOL is worth: itself.
pub const SOL_CALCULATOR: Address =
    Address::from_str_const("wsoGmxQLSvwWpuaidCApxN5kEowLe2HLQLJhCQnj4bE");

/// **A program that says what a stake pool's token is worth**, and what it
/// reads: its own state, the stake pools' program and that one's data
/// account (it refuses once that program is upgraded, until its manager
/// says it still holds).
#[derive(Debug, PartialEq, Eq)]
pub struct Calculator {
    pub program: Address,
    pub state: Address,
    pub pools: Address,
    pub pools_data: Address,
}

/// One for each deploy of the stake pool program: its own, and Sanctum's
/// two.
pub static CALCULATORS: [Calculator; 3] = [
    Calculator {
        program: Address::from_str_const("sp1V4h2gWorkGhVcazBc22Hfo2f5sd7jcjT4EDPrWFF"),
        state: Address::from_str_const("7orJ4kDhn1Ewp54j29tBzUWDFGhyimhYi7sxybZcphHd"),
        pools: dad_venue_stake_pool::program::PROGRAM,
        pools_data: Address::from_str_const("EmiU8AQkB2sswTxVB6aCmsAJftoowZGGDXuytm6X65R3"),
    },
    Calculator {
        program: Address::from_str_const("sspUE1vrh7xRoXxGsg7vR1zde2WdGtJRbyK9uRumBDy"),
        state: Address::from_str_const("84C2M1NcmqFiP37qHKzuz8ydyyjCrzNqY77GhvHtCpyf"),
        pools: Address::from_str_const("SP12tWFxD9oJsVWNavTTBZvMbA6gkAmxtVgxdqvyvhY"),
        pools_data: Address::from_str_const("Cn5fegqLh8Fmvffisr4Wk3LmuaUgMMzTFfEuidpZFsvV"),
    },
    Calculator {
        program: Address::from_str_const("ssmbu3KZxgonUtjEMCKspZzxvUQCxAFnyh1rcHUeEDo"),
        state: Address::from_str_const("Ehcuy2BzuY9BscqcH2K43tDKqoi6xQHxChtVjzrMfvU8"),
        pools: Address::from_str_const("SPMBzsVUuoHA4Jm6KunbsotaahvVikZs1JyTW6iJvbn"),
        pools_data: Address::from_str_const("HxBTMuB7cFBPVWVJjTi9iBF8MPd7mfY1QnrrWfLAySFd"),
    },
];

/// The programs a swap names besides its own, with their images: the
/// pricing program, the calculators, and the stake pools' programs, whose
/// data accounts it names too.
pub const ALSO_LOADS: [(Address, Image); 8] = [
    (PRICING, Image::Upgradeable(31_205)),
    (SOL_CALCULATOR, Image::Upgradeable(138_621)),
    (CALCULATORS[0].program, Image::Upgradeable(414_925)),
    (CALCULATORS[1].program, Image::Upgradeable(414_925)),
    (CALCULATORS[2].program, Image::Upgradeable(207_517)),
    (CALCULATORS[0].pools, dad_venue_stake_pool::IMAGE),
    (CALCULATORS[1].pools, dad_venue_stake_pool::IMAGE),
    (CALCULATORS[2].pools, dad_venue_stake_pool::IMAGE),
];

/// The first byte of the program's instructions.
pub mod instruction {
    /// A swap that pins its input, and one that pins its output, to INF and
    /// from it too.
    pub const SWAP_EXACT_IN: [u8; 1] = [23];
    pub const SWAP_EXACT_OUT: [u8; 1] = [24];
    /// The program's earlier swaps, which other callers may still send, and
    /// the two that mint and burn INF, which it had apart.
    pub const SWAP_EXACT_IN_V1: [u8; 1] = [1];
    pub const SWAP_EXACT_OUT_V1: [u8; 1] = [2];
    pub const ADD_LIQUIDITY: [u8; 1] = [3];
    pub const REMOVE_LIQUIDITY: [u8; 1] = [4];
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
    use dad_token::pda;

    /// The pool's accounts, the slab and the calculators' states are where
    /// their programs derive them.
    #[test]
    fn the_accounts_are_at_their_seeds() {
        let at = |seed: &[u8], program: &Address| pda::find(&[seed], program).unwrap().0;
        assert_eq!(at(b"state", &PROGRAM), STATE);
        assert_eq!(at(b"lst-state-list", &PROGRAM), LIST);
        assert_eq!(at(b"slab", &PRICING), SLAB);
        let sol = pda::ata(&STATE, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT);
        assert_eq!(sol, Some(SOL_RESERVE));
        for calculator in &CALCULATORS {
            assert_eq!(at(b"state", &calculator.program), calculator.state);
        }
    }
}
