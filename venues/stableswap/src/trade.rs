//! **A swap, as the program's instruction**: `swap`, an exact input and the
//! least output accepted, the same sixteen accounts either way.

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction, Side};

use crate::program::{instruction, Token, EXCHANGE, PROGRAM};

/// The length of the instruction's data: the discriminator, two amounts.
pub const DATA_LEN: usize = 24;
/// Where the amount sits in the data: what a route's step patches.
pub const AMOUNT_IN_AT: u16 = 8;
/// Where the least output accepted sits in the data.
pub const MIN_OUT_AT: u16 = 16;

/// The places, among a swap's accounts, of the pair and of the two mints
/// of the swap: a swap does not write its pair.
pub const PAIR_AT: usize = 10;
pub const MINT_IN_AT: usize = 2;
pub const MINT_OUT_AT: usize = 3;
/// The place of the instructions sysvar, where a proof signed by the
/// exchange's router goes with the swap: the swap then runs at the fee the
/// proof names, not at the pair's.
pub const PROOF_AT: usize = 11;
/// What a swap names there when it carries no proof: the program's own
/// address.
pub const NO_PROOF: Address = PROGRAM;

/// The accounts of a swap, each already resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accounts {
    pub pair: Address,
    /// The trader: the only signer.
    pub trader: Address,
    /// The trader's account of the input, and the one paid the output.
    pub source: Address,
    pub destination: Address,
    pub gives: Side,
    pub receives: Side,
    pub token_in: Token,
    pub token_out: Token,
}

/// The swap of exactly `amount_in` for `min_out` at least.
pub fn swap(a: &Accounts, amount_in: u64, min_out: u64) -> Instruction {
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    let read = |key| AccountMeta::new_readonly(key, false);
    let write = |key| AccountMeta::new(key, false);
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new_readonly(a.trader, true),
            write(EXCHANGE),
            read(a.gives.mint),
            read(a.receives.mint),
            read(a.token_in.state),
            read(a.token_out.state),
            write(a.token_in.vault),
            write(a.token_out.vault),
            write(a.source),
            write(a.destination),
            read(a.pair),
            read(NO_PROOF),
            read(SYSTEM_PROGRAM),
            read(ASSOCIATED_TOKEN_PROGRAM),
            read(a.gives.token_program),
            read(a.receives.token_program),
        ],
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data is the discriminator and the two amounts where the
    /// constants say; the trader alone signs, and the pair is named where
    /// the module says, and not written.
    #[test]
    fn the_data_is_a_discriminator_and_two_amounts() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let side = |mint| Side {
            mint,
            token_program: key(9),
            native: false,
        };
        let token = |n| Token {
            state: key(n),
            vault: key(n + 1),
        };
        let accounts = Accounts {
            pair: key(1),
            trader: key(2),
            source: key(3),
            destination: key(4),
            gives: side(key(5)),
            receives: side(key(6)),
            token_in: token(10),
            token_out: token(20),
        };
        let ix = swap(&accounts, 0x0102_0304_0506_0708, 0x1112_1314_1516_1718);
        assert_eq!(ix.accounts.len(), 16);
        assert_eq!(ix.accounts[PAIR_AT].pubkey, accounts.pair);
        assert_eq!(ix.accounts[MINT_IN_AT].pubkey, key(5));
        assert_eq!(ix.accounts[MINT_OUT_AT].pubkey, key(6));
        assert_eq!(ix.accounts[PROOF_AT].pubkey, NO_PROOF);
        let signers: Vec<usize> = (0..16).filter(|i| ix.accounts[*i].is_signer).collect();
        let written: Vec<usize> = (0..16).filter(|i| ix.accounts[*i].is_writable).collect();
        assert_eq!((signers, written), (vec![0], vec![1, 6, 7, 8, 9]));
        assert_eq!(ix.data.len(), DATA_LEN);
        assert_eq!(ix.data[..8], instruction::SWAP);
        let (amount, least) = (usize::from(AMOUNT_IN_AT), usize::from(MIN_OUT_AT));
        assert_eq!(
            ix.data[amount..amount + 8],
            0x0102_0304_0506_0708u64.to_le_bytes()
        );
        assert_eq!(
            ix.data[least..least + 8],
            0x1112_1314_1516_1718u64.to_le_bytes()
        );
    }
}
