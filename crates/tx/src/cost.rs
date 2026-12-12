//! **What a transaction costs besides the swap's amount**: the base fee of
//! its signatures, and the rent of the token accounts it creates.
//!
//! The rent is the cost nobody says: a token account created on the way
//! is lamports that leave the wallet, a few basis points of a large swap
//! and more than the swap itself of a small one. A venue's own accounts
//! (an account its instruction creates or extends) are the leg's to
//! declare ([`dad_venue::Leg::payer_rent`]) and are not counted here.

use dad_token::account::TOKEN_ACCOUNT_LEN;
use dad_token::address::{
    is_token_program, ASSOCIATED_TOKEN_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM,
};
use dad_token::{mint, rent};
use solana_address::Address;
use solana_instruction::Instruction;

use crate::ix::{CLOSE_ACCOUNT, CREATE, CREATE_IDEMPOTENT};
use crate::message;

/// Lamports of base fee a signature.
pub const BASE_FEE_LAMPORTS_PER_SIGNATURE: u64 = 5_000;

/// The least a token account of a Token-2022 mint is: the 165 bytes of
/// every token account, the byte that says it is one, and the empty
/// extension every associated account of that program carries.
pub const TOKEN_2022_ACCOUNT_LEN_LEAST: usize = TOKEN_ACCOUNT_LEN + 5;

/// The base fee of the message of `instructions`: one fee for the payer's
/// signature and one for every other signer's.
pub fn base_fee(payer: &Address, instructions: &[Instruction]) -> u64 {
    BASE_FEE_LAMPORTS_PER_SIGNATURE.saturating_mul(message::signers(payer, instructions) as u64)
}

/// The rent a transaction puts into the token accounts it creates, and
/// how much of it comes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RentCost {
    /// Lamports deposited in the accounts the transaction creates. They
    /// must be in the wallet for it to land, also when they come back.
    pub deposited: u64,
    /// How much of that the transaction's own closes return: only of
    /// accounts it creates and closes. Closing an account that was there
    /// returns rent paid before, which is no cost of this transaction and
    /// no gain of it.
    pub refunded: u64,
    /// `false` when the length of an account created is not known: a
    /// Token-2022 mint that is not held or carries an extension whose
    /// account nobody measured, or bytes that are not a mint.
    /// `deposited` is then the least it can be, not the amount.
    pub exact: bool,
}

impl RentCost {
    /// What stays out of the wallet once the transaction landed.
    pub fn retained(&self) -> u64 {
        self.deposited.saturating_sub(self.refunded)
    }
}

/// **The rent `instructions` deposit and take back**, read from the
/// instructions themselves: every associated token account one of them
/// creates (the associated token program's `Create` and
/// `CreateIdempotent`), and every close of one of those.
///
/// It is the rent of the transaction, with one wallet in mind: who pays a
/// create and whom a close pays are not read. In a swap's transaction both
/// are the wallet that swaps; a caller that builds for two wallets counts
/// each one's itself.
///
/// It is the cost for a wallet that has none of the accounts. An account
/// that is already there costs nothing, and the instruction that would
/// create it is sent all the same, because the world moves between the
/// quote and the signature: so every one counts. A number that is the most
/// leaves the client to check it has the lamports; one that is the least
/// would not.
///
/// `mint` gives a mint's bytes when the caller holds them: the length of a
/// Token-2022 account follows its mint's extensions. Without them an SPL
/// Token account is still its one length, and a Token-2022 one is counted
/// at the least it can be and said not exact.
pub fn rent<F>(mint: F, instructions: &[Instruction], lamports_per_byte: u64) -> RentCost
where
    F: Fn(&Address) -> Option<Vec<u8>>,
{
    let mut exact = true;
    // Each account created, once, with what it deposits.
    let mut created: Vec<(Address, u64)> = Vec::new();
    for ix in instructions {
        let creates = ix.program_id == ASSOCIATED_TOKEN_PROGRAM
            && matches!(ix.data.as_slice(), [] | [CREATE] | [CREATE_IDEMPOTENT]);
        if !creates {
            continue;
        }
        // payer, account, owner, mint, system program, token program.
        let (Some(account), Some(of_mint), Some(token_program)) =
            (ix.accounts.get(1), ix.accounts.get(3), ix.accounts.get(5))
        else {
            continue;
        };
        if created.iter().any(|(key, _)| *key == account.pubkey) {
            continue;
        }
        let token_program = &token_program.pubkey;
        let known = match mint(&of_mint.pubkey) {
            Some(bytes) => mint::token_account_len(&bytes, token_program)
                .ok()
                .flatten(),
            // An SPL Token account has one length, whatever its mint.
            None => (*token_program == TOKEN_PROGRAM).then_some(TOKEN_ACCOUNT_LEN),
        };
        let len = known.unwrap_or_else(|| {
            exact = false;
            if *token_program == TOKEN_2022_PROGRAM {
                TOKEN_2022_ACCOUNT_LEN_LEAST
            } else {
                TOKEN_ACCOUNT_LEN
            }
        });
        created.push((account.pubkey, rent::exempt(len, lamports_per_byte)));
    }
    let deposited = created
        .iter()
        .fold(0u64, |sum, (_, rent)| sum.saturating_add(*rent));
    let mut refunded = 0u64;
    let mut closed: Vec<Address> = Vec::new();
    for ix in instructions {
        if !is_token_program(&ix.program_id) || ix.data != [CLOSE_ACCOUNT] {
            continue;
        }
        let Some(account) = ix.accounts.first() else {
            continue;
        };
        // An account closes once: a second close of it fails.
        if closed.contains(&account.pubkey) {
            continue;
        }
        if let Some((_, rent)) = created.iter().find(|(key, _)| *key == account.pubkey) {
            refunded = refunded.saturating_add(*rent);
            closed.push(account.pubkey);
        }
    }
    RentCost {
        deposited,
        refunded,
        exact,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ix;
    use dad_token::pda;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// A mint of 82 bytes, initialized.
    fn plain_mint() -> Vec<u8> {
        let mut bytes = vec![0u8; 82];
        bytes[44] = 6;
        bytes[45] = 1;
        bytes
    }

    const RATE: u64 = 5_080;

    /// An account the transaction creates deposits the rent of its length,
    /// and that comes back only if the same transaction closes it.
    #[test]
    fn rent_is_of_the_accounts_created_and_closed_here() {
        let (payer, spl, t22) = (key(1), key(2), key(3));
        let create_spl = ix::create_associated_account(&payer, &payer, &spl, &TOKEN_PROGRAM, &())
            .unwrap()
            .0;
        let create_t22 =
            ix::create_associated_account(&payer, &payer, &t22, &TOKEN_2022_PROGRAM, &())
                .unwrap()
                .0;
        let spl_account = pda::ata(&payer, &TOKEN_PROGRAM, &spl).unwrap();
        let t22_account = pda::ata(&payer, &TOKEN_2022_PROGRAM, &t22).unwrap();
        let close_spl = ix::close_account(&TOKEN_PROGRAM, &spl_account, &payer, &payer);
        let close_t22 = ix::close_account(&TOKEN_2022_PROGRAM, &t22_account, &payer, &payer);
        let close_other = ix::close_account(&TOKEN_PROGRAM, &key(9), &payer, &payer);
        let held = |k: &Address| (*k == spl || *k == t22).then(plain_mint);
        // (128 + 165) × 5,080 and (128 + 170) × 5,080.
        let (of_spl, of_t22) = (1_488_440, 1_513_840);
        assert_eq!(rent::exempt(TOKEN_ACCOUNT_LEN, RATE), of_spl);
        assert_eq!(rent::exempt(TOKEN_2022_ACCOUNT_LEN_LEAST, RATE), of_t22);

        let cost = rent(
            held,
            &[create_spl.clone(), close_spl.clone(), close_other.clone()],
            RATE,
        );
        assert_eq!(
            cost,
            RentCost {
                deposited: of_spl,
                refunded: of_spl,
                exact: true
            }
        );
        assert_eq!(cost.retained(), 0);
        // Both created, one closed: the other's rent stays out.
        let cost = rent(
            held,
            &[create_spl.clone(), create_t22.clone(), close_t22.clone()],
            RATE,
        );
        assert_eq!(
            (cost.deposited, cost.refunded, cost.exact, cost.retained()),
            (of_spl + of_t22, of_t22, true, of_spl)
        );
        // The same account created twice deposits once; closed twice it
        // comes back once.
        let cost = rent(
            held,
            &[
                create_spl.clone(),
                create_spl.clone(),
                close_spl.clone(),
                close_spl.clone(),
            ],
            RATE,
        );
        assert_eq!((cost.deposited, cost.refunded), (of_spl, of_spl));
        // A close of an account that was there returns nothing of this
        // transaction's, whatever comes first.
        let cost = rent(
            held,
            &[close_spl.clone(), close_other, create_t22.clone()],
            RATE,
        );
        assert_eq!((cost.deposited, cost.refunded), (of_t22, 0));
        // Nothing created: nothing.
        assert_eq!(
            rent(held, &[ix::transfer(&payer, &key(5), 1)], RATE),
            RentCost {
                deposited: 0,
                refunded: 0,
                exact: true
            }
        );
        // The rate is the caller's.
        assert_eq!(
            rent(held, &[create_spl], 6_960).deposited,
            (128 + 165) * 6_960
        );
    }

    /// Without its mint an SPL Token account is still 165 bytes; a
    /// Token-2022 one is counted at its least and said not exact, and so
    /// is one whose mint does not read or carries an extension nobody
    /// measured.
    #[test]
    fn a_length_nobody_knows_is_the_least_and_says_so() {
        let (payer, spl, t22) = (key(1), key(2), key(3));
        let create_spl = ix::create_associated_account(&payer, &payer, &spl, &TOKEN_PROGRAM, &())
            .unwrap()
            .0;
        let create_t22 =
            ix::create_associated_account(&payer, &payer, &t22, &TOKEN_2022_PROGRAM, &())
                .unwrap()
                .0;
        let blind = |_: &Address| None;
        assert_eq!(
            rent(blind, std::slice::from_ref(&create_spl), RATE),
            RentCost {
                deposited: 1_488_440,
                refunded: 0,
                exact: true
            }
        );
        assert_eq!(
            rent(blind, std::slice::from_ref(&create_t22), RATE),
            RentCost {
                deposited: 1_513_840,
                refunded: 0,
                exact: false
            }
        );
        // Bytes that are not a mint.
        let garbage = |_: &Address| Some(vec![1, 2, 3]);
        assert_eq!(
            rent(garbage, std::slice::from_ref(&create_spl), RATE),
            RentCost {
                deposited: 1_488_440,
                refunded: 0,
                exact: false
            }
        );
        assert!(!rent(garbage, std::slice::from_ref(&create_t22), RATE).exact);
        // A Token-2022 mint with a transfer fee: its account carries the
        // amount withheld, twelve bytes more.
        let with_fee = |_: &Address| {
            let mut bytes = plain_mint();
            bytes.resize(165, 0);
            bytes.push(1);
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&108u16.to_le_bytes());
            bytes.extend_from_slice(&[0; 108]);
            Some(bytes)
        };
        assert_eq!(
            rent(with_fee, std::slice::from_ref(&create_t22), RATE),
            RentCost {
                deposited: (128 + 170 + 12) * RATE,
                refunded: 0,
                exact: true
            }
        );
        // An extension no account length is known for (number 200).
        let unknown = |_: &Address| {
            let mut bytes = plain_mint();
            bytes.resize(165, 0);
            bytes.push(1);
            bytes.extend_from_slice(&200u16.to_le_bytes());
            bytes.extend_from_slice(&2u16.to_le_bytes());
            bytes.extend_from_slice(&[0; 2]);
            Some(bytes)
        };
        assert_eq!(
            rent(unknown, &[create_t22], RATE),
            RentCost {
                deposited: 1_513_840,
                refunded: 0,
                exact: false
            }
        );
    }

    /// Only the associated token program's two creates and the token
    /// programs' close are read; an instruction that only looks like one
    /// is not.
    #[test]
    fn only_a_create_and_a_close_are_read() {
        let (payer, spl) = (key(1), key(2));
        let create = ix::create_associated_account(&payer, &payer, &spl, &TOKEN_PROGRAM, &())
            .unwrap()
            .0;
        let account = create.accounts[1].pubkey;
        let blind = |_: &Address| None;
        let of_spl = 1_488_440;
        // `Create`, with its byte or with no data at all, creates too.
        for data in [vec![], vec![0], vec![1]] {
            let mut plain = create.clone();
            plain.data = data;
            assert_eq!(rent(blind, &[plain], RATE).deposited, of_spl);
        }
        // Another instruction of the program, and data that only starts
        // like a create.
        for data in [vec![2], vec![1, 0], vec![0, 0]] {
            let mut other = create.clone();
            other.data = data;
            assert_eq!(rent(blind, &[other], RATE).deposited, 0);
        }
        // Another program with the same data and accounts.
        let mut elsewhere = create.clone();
        elsewhere.program_id = key(77);
        assert_eq!(rent(blind, &[elsewhere], RATE).deposited, 0);
        // Too few accounts to be one.
        let mut short = create.clone();
        short.accounts.truncate(5);
        assert_eq!(rent(blind, &[short], RATE).deposited, 0);
        // A close by a program that is not a token program, a token
        // program's instruction that is not a close, and data that only
        // starts like one.
        let close = ix::close_account(&TOKEN_PROGRAM, &account, &payer, &payer);
        let mut foreign = close.clone();
        foreign.program_id = key(77);
        let sync = ix::sync_native(&TOKEN_PROGRAM, &account);
        let mut longer = close.clone();
        longer.data = vec![9, 0];
        assert_eq!(
            rent(blind, &[create.clone(), foreign, sync, longer], RATE).refunded,
            0
        );
        // A close with no account.
        let mut empty = close.clone();
        empty.accounts.clear();
        assert_eq!(rent(blind, &[create.clone(), empty], RATE).refunded, 0);
        assert_eq!(rent(blind, &[create, close], RATE).refunded, of_spl);
    }

    /// An account created or closed more than once counts once, wherever
    /// in the transaction the repeats are.
    #[test]
    fn a_repeat_counts_once_wherever_it_is() {
        let payer = key(1);
        let blind = |_: &Address| None;
        let create = |mint: u8| {
            ix::create_associated_account(&payer, &payer, &key(mint), &TOKEN_PROGRAM, &())
                .unwrap()
                .0
        };
        let close = |mint: u8| {
            ix::close_account(
                &TOKEN_PROGRAM,
                &create(mint).accounts[1].pubkey,
                &payer,
                &payer,
            )
        };
        let of_spl = 1_488_440;
        let cost = rent(blind, &[create(2), create(3), create(2)], RATE);
        assert_eq!((cost.deposited, cost.refunded), (2 * of_spl, 0));
        let cost = rent(
            blind,
            &[create(2), create(3), close(2), close(3), close(2)],
            RATE,
        );
        assert_eq!((cost.deposited, cost.refunded), (2 * of_spl, 2 * of_spl));
    }

    /// What decides a length is the token program the create names and the
    /// mint's own bytes: no bytes at all are no mint, and a program that
    /// is no token program has no account length.
    #[test]
    fn a_length_is_the_named_programs_and_the_mints() {
        let (payer, mint) = (key(1), key(2));
        let spl = ix::create_associated_account(&payer, &payer, &mint, &TOKEN_PROGRAM, &())
            .unwrap()
            .0;
        let empty = |_: &Address| Some(Vec::new());
        assert_eq!(
            rent(empty, std::slice::from_ref(&spl), RATE),
            RentCost {
                deposited: 1_488_440,
                refunded: 0,
                exact: false
            }
        );
        // A create that names a program that is no token program, with and
        // without the mint's bytes.
        let mut odd = spl.clone();
        odd.accounts[5].pubkey = key(77);
        for held in [None, Some(plain_mint())] {
            let cost = rent(|_| held.clone(), std::slice::from_ref(&odd), RATE);
            assert_eq!((cost.deposited, cost.exact), (1_488_440, false));
        }
        // The mint asked for is the create's fourth account.
        let asked = std::cell::RefCell::new(Vec::new());
        rent(
            |k: &Address| {
                asked.borrow_mut().push(*k);
                None
            },
            &[spl],
            RATE,
        );
        assert_eq!(*asked.borrow(), vec![mint]);
    }

    #[test]
    fn the_base_fee_is_a_signature_each() {
        let payer = key(1);
        assert_eq!(base_fee(&payer, &[]), 5_000);
        assert_eq!(base_fee(&payer, &[ix::transfer(&payer, &key(2), 1)]), 5_000);
        let two = [
            ix::transfer(&payer, &key(2), 1),
            ix::close_account(&TOKEN_PROGRAM, &key(3), &payer, &key(4)),
        ];
        assert_eq!(base_fee(&payer, &two), 10_000);
        let three = [
            two[0].clone(),
            two[1].clone(),
            ix::close_account(&TOKEN_PROGRAM, &key(3), &payer, &key(5)),
        ];
        assert_eq!(base_fee(&payer, &three), 15_000);
        assert_eq!(BASE_FEE_LAMPORTS_PER_SIGNATURE, 5_000);
    }
}
