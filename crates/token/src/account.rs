//! **A token account's bytes.**
//!
//! A token account starts with its mint, its owner and its balance, and
//! says at byte 108 whether it is initialized or frozen. Under SPL Token it
//! is 165 bytes. Under Token-2022 it is 165 bytes, or longer with a byte
//! that says "account" right after them and its extensions after that.
//! Bytes of any other shape are not a token account: the token programs
//! refuse them, and so does this module.

use dad_venue::{Accounts, Address, Refusal};

use crate::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};

/// The length of a token account before any extension, under either token
/// program.
pub const TOKEN_ACCOUNT_LEN: usize = 165;

/// The length of a multisig account: the token programs take an account of
/// this length for nothing else.
pub(crate) const MULTISIG_LEN: usize = 355;

const AMOUNT_OFFSET: usize = 64;
const STATE_OFFSET: usize = 108;
const STATE_INITIALIZED: u8 = 1;
const STATE_FROZEN: u8 = 2;
/// The byte after the base that tells an account from a mint, where there
/// are extensions.
const ACCOUNT_TYPE_ACCOUNT: u8 = 2;

/// **Whether two accounts' bytes are one token account of `token_program`
/// but for its balance**: both read as one, and every byte but the
/// balance's is the same.
pub fn same_but_balance(a: &[u8], b: &[u8], token_program: &Address) -> bool {
    let rest = AMOUNT_OFFSET + 8;
    decode(a, token_program).is_some()
        && a.len() == b.len()
        && a.get(..AMOUNT_OFFSET) == b.get(..AMOUNT_OFFSET)
        && a.get(rest..) == b.get(rest..)
}

/// What a swap reads of a token account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenAccount {
    pub mint: Address,
    pub owner: Address,
    pub amount: u64,
    /// The account is frozen: it can neither send nor receive.
    pub frozen: bool,
}

/// **A token account of `token_program` from its bytes.** `None` for bytes
/// the program would not take as one of its accounts: another length, a
/// mint, a multisig, an account never initialized, or a program that is
/// not a token program.
pub fn decode(data: &[u8], token_program: &Address) -> Option<TokenAccount> {
    let shaped = if *token_program == TOKEN_PROGRAM {
        data.len() == TOKEN_ACCOUNT_LEN
    } else if *token_program == TOKEN_2022_PROGRAM {
        data.len() == TOKEN_ACCOUNT_LEN
            || (data.len() != MULTISIG_LEN
                && data.get(TOKEN_ACCOUNT_LEN) == Some(&ACCOUNT_TYPE_ACCOUNT))
    } else {
        false
    };
    let frozen = match data.get(STATE_OFFSET) {
        Some(&STATE_INITIALIZED) => false,
        Some(&STATE_FROZEN) => true,
        _ => return None,
    };
    if !shaped {
        return None;
    }
    Some(TokenAccount {
        mint: Address::try_from(data.get(..32)?).ok()?,
        owner: Address::try_from(data.get(32..64)?).ok()?,
        amount: u64::from_le_bytes(
            data.get(AMOUNT_OFFSET..AMOUNT_OFFSET + 8)?
                .try_into()
                .ok()?,
        ),
        frozen,
    })
}

/// **The token account at `key`**, from what the caller holds. The account
/// must belong to a token program and read as one of its accounts: the same
/// bytes under another owner, or a mint of the same program, are not a
/// balance.
pub fn read(accounts: &dyn Accounts, key: &Address) -> Result<TokenAccount, Refusal> {
    let account = accounts.account(key)?;
    decode(&account.data, &account.owner)
        .ok_or(Refusal::Degenerate("the account is not a token account"))
}

/// The balance of the token account at `key` ([`read`]).
pub fn balance(accounts: &dyn Accounts, key: &Address) -> Result<u64, Refusal> {
    read(accounts, key).map(|account| account.amount)
}

/// **Whether a token account requires a memo on what it receives**: a
/// Token-2022 account whose memo-transfer extension is set. An account of
/// the base length has no extension. `None` for bytes that are not a token
/// account's with its extensions well laid out: what they require is not
/// known.
pub fn requires_memo(data: &[u8]) -> Option<bool> {
    const MEMO_TRANSFER: u16 = 8;
    if data.len() == TOKEN_ACCOUNT_LEN {
        return Some(false);
    }
    if data.get(TOKEN_ACCOUNT_LEN) != Some(&ACCOUNT_TYPE_ACCOUNT) {
        return None;
    }
    let mut rest = data.get(TOKEN_ACCOUNT_LEN + 1..)?;
    // An extension is its type, its length and its value; a type of zero,
    // or fewer bytes than a type and a length, is the end.
    while let Some((head, values)) = rest.split_first_chunk::<4>() {
        let [kind_low, kind_high, len_low, len_high] = *head;
        let kind = u16::from_le_bytes([kind_low, kind_high]);
        if kind == 0 {
            break;
        }
        let len = usize::from(u16::from_le_bytes([len_low, len_high]));
        let (value, after) = values.split_at_checked(len)?;
        if kind == MEMO_TRANSFER {
            return match value {
                [0] => Some(false),
                [1] => Some(true),
                _ => None,
            };
        }
        rest = after;
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_venue::Account;
    use std::collections::HashMap;
    use std::sync::Arc;

    const KEY: Address = Address::new_from_array([1; 32]);

    /// A token account of `len` bytes, written field by field: a mint of
    /// 0xA1, an owner of 0xB2, the balance, the state.
    fn token_account(balance: u64, state: u8, len: usize) -> Vec<u8> {
        let mut d = vec![0u8; len];
        let mut put = |at: usize, bytes: &[u8]| {
            if let Some(slot) = d.get_mut(at..at + bytes.len()) {
                slot.copy_from_slice(bytes);
            }
        };
        put(0, &[0xA1; 32]);
        put(32, &[0xB2; 32]);
        put(64, &balance.to_le_bytes());
        put(108, &[state]);
        put(165, &[2]);
        d
    }

    fn held(owner: Address, data: Vec<u8>) -> HashMap<Address, Account> {
        [(
            KEY,
            Account {
                data: Arc::from(data),
                owner,
                lamports: 1,
            },
        )]
        .into()
    }

    #[test]
    fn a_token_account_reads_field_by_field() {
        let d = token_account(0x0102_0304_0506_0708, 1, TOKEN_ACCOUNT_LEN);
        for program in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
            assert_eq!(
                decode(&d, &program),
                Some(TokenAccount {
                    mint: Address::new_from_array([0xA1; 32]),
                    owner: Address::new_from_array([0xB2; 32]),
                    amount: 0x0102_0304_0506_0708,
                    frozen: false,
                })
            );
        }
        let frozen = token_account(5, 2, TOKEN_ACCOUNT_LEN);
        assert_eq!(
            decode(&frozen, &TOKEN_PROGRAM).map(|a| a.frozen),
            Some(true)
        );
        // With extensions, under Token-2022 only.
        let long = token_account(7, 1, 182);
        assert_eq!(
            decode(&long, &TOKEN_2022_PROGRAM).map(|a| a.amount),
            Some(7)
        );
        assert_eq!(decode(&long, &TOKEN_PROGRAM), None);
    }

    /// What the token programs refuse as an account is refused here: never
    /// initialized, a state nobody knows, one byte short, a mint, a
    /// multisig, another program.
    #[test]
    fn bytes_that_are_not_a_token_account_have_no_balance() {
        let good = token_account(42, 1, TOKEN_ACCOUNT_LEN);
        assert!(decode(&good, &TOKEN_2022_PROGRAM).is_some());
        for state in [0, 3, 255] {
            let d = token_account(42, state, TOKEN_ACCOUNT_LEN);
            assert_eq!(decode(&d, &TOKEN_PROGRAM), None, "state {state}");
            assert_eq!(decode(&d, &TOKEN_2022_PROGRAM), None, "state {state}");
        }
        assert_eq!(decode(&[0u8; TOKEN_ACCOUNT_LEN], &TOKEN_PROGRAM), None);
        assert_eq!(decode(&good[..164], &TOKEN_PROGRAM), None);
        assert_eq!(decode(&good[..164], &TOKEN_2022_PROGRAM), None);
        // 166 bytes and more say what they are at byte 165: a mint says 1.
        let mut mint = token_account(42, 1, 203);
        mint[165] = 1;
        assert_eq!(decode(&mint, &TOKEN_2022_PROGRAM), None);
        // The length of a multisig, whatever byte 165 says; one byte to
        // either side is an account again.
        assert_eq!(
            decode(&token_account(42, 1, 355), &TOKEN_2022_PROGRAM),
            None
        );
        for len in [354, 356] {
            assert!(decode(&token_account(42, 1, len), &TOKEN_2022_PROGRAM).is_some());
        }
        assert_eq!(decode(&good, &Address::new_from_array([9; 32])), None);
        assert_eq!(decode(&[], &TOKEN_PROGRAM), None);
    }

    #[test]
    fn a_balance_is_read_only_from_a_token_account_the_caller_holds() {
        for program in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
            let chain = held(program, token_account(42, 1, TOKEN_ACCOUNT_LEN));
            assert_eq!(balance(&chain, &KEY), Ok(42));
            assert_eq!(read(&chain, &KEY).map(|a| a.frozen), Ok(false));
        }
        let foreign = held(
            Address::new_from_array([9; 32]),
            token_account(42, 1, TOKEN_ACCOUNT_LEN),
        );
        assert!(matches!(
            balance(&foreign, &KEY),
            Err(Refusal::Degenerate(_))
        ));
        // A mint of the same program has eight bytes at the same place.
        let mint = held(TOKEN_PROGRAM, token_account(42, 1, 82));
        assert!(matches!(balance(&mint, &KEY), Err(Refusal::Degenerate(_))));
        assert_eq!(balance(&(), &KEY), Err(Refusal::NotHeld(KEY)));
    }
}
