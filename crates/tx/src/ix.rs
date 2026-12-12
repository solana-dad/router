//! **The instructions a swap's transaction carries around the venue's
//! own**: an associated token account created if it is not there, SOL
//! wrapped and unwrapped, a transfer of lamports, the compute budget.
//!
//! Each is a program's fixed encoding, written here byte by byte.

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, COMPUTE_BUDGET_PROGRAM, SYSTEM_PROGRAM};
use dad_token::{account as token_account, pda};
use dad_venue::{Accounts, Held};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};

use crate::budget::Creation;

/// The associated token program's `Create`, which fails when the account
/// is there. The same instruction with no data at all is that one too.
pub const CREATE: u8 = 0;
/// The associated token program's `CreateIdempotent`.
pub const CREATE_IDEMPOTENT: u8 = 1;
/// The system program's `Transfer`, a `u32`.
pub const SYSTEM_TRANSFER: u32 = 2;
/// The token programs' `CloseAccount`.
pub const CLOSE_ACCOUNT: u8 = 9;
/// The token programs' `SyncNative`.
pub const SYNC_NATIVE: u8 = 17;
/// The compute budget program's `SetComputeUnitLimit`.
pub const SET_COMPUTE_UNIT_LIMIT: u8 = 2;
/// The compute budget program's `SetComputeUnitPrice`.
pub const SET_COMPUTE_UNIT_PRICE: u8 = 3;
/// The compute budget program's `SetLoadedAccountsDataSizeLimit`.
pub const SET_LOADED_ACCOUNTS_DATA_SIZE_LIMIT: u8 = 4;

/// **Creates `owner`'s associated token account of `mint`, or does nothing
/// when it is there**, with `payer` paying its rent: the instruction, and
/// what the compute limit is told of it ([`Creation`]), made together
/// from the one derivation of the account's address and from what
/// `accounts` holds there.
///
/// The two belong to each other. The instruction is not free where the
/// account is there, and what it burns goes by what it meets and by the
/// bump of the address: a transaction that carries one hands its
/// [`Creation`] to [`crate::budget::compute_limit`], for every one it
/// carries.
///
/// `None` where there is nothing to send:
///
/// - the account has no address;
/// - what `accounts` holds at the address makes the instruction fail on
///   chain: an account of another program than the system program or
///   `token_program`, or one of `token_program` that is not `owner`'s
///   token account of `mint` (never initialized, another owner's, of
///   another mint). The associated token program refuses each, and a
///   transaction that carried the instruction would not land.
///
/// What `accounts` holds is the caller's copy, and a copy can be behind
/// the chain: [`Creation`] says what that costs.
pub fn create_associated_account(
    payer: &Address,
    owner: &Address,
    mint: &Address,
    token_program: &Address,
    accounts: &dyn Accounts,
) -> Option<(Instruction, Creation)> {
    let at = pda::ata_with_bump(owner, token_program, mint)?;
    create_associated_account_at(payer, owner, mint, token_program, at, accounts)
}

/// **[`create_associated_account`] at an address already derived**, with
/// its bump: what a caller that keeps the addresses it derived sends,
/// deriving nothing. `at` must be `owner`'s associated account of `mint`
/// under `token_program` and its bump, as [`pda::ata_with_bump`] gives
/// them: the instruction and the compute it is declared at go by them.
pub fn create_associated_account_at(
    payer: &Address,
    owner: &Address,
    mint: &Address,
    token_program: &Address,
    at: (Address, u8),
    accounts: &dyn Accounts,
) -> Option<(Instruction, Creation)> {
    let (account, bump) = at;
    let creation = match accounts.get(&account) {
        Held::Present(held) if held.owner == *token_program => {
            let found = token_account::decode(&held.data, token_program)?;
            if found.owner != *owner || found.mint != *mint {
                return None;
            }
            Creation::Found { bump }
        }
        Held::Present(held) if held.owner == SYSTEM_PROGRAM => Creation::Funded {
            bump,
            token_program: *token_program,
        },
        Held::Present(_) => return None,
        Held::Absent => Creation::Made {
            bump,
            token_program: *token_program,
        },
        Held::NotHeld => Creation::Funded {
            bump,
            token_program: *token_program,
        },
    };
    let instruction = Instruction {
        program_id: ASSOCIATED_TOKEN_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(account, false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
            AccountMeta::new_readonly(*token_program, false),
        ],
        data: vec![CREATE_IDEMPOTENT],
    };
    Some((instruction, creation))
}

/// Moves `lamports` from `from`, which signs, to `to`.
pub fn transfer(from: &Address, to: &Address, lamports: u64) -> Instruction {
    let mut data = Vec::with_capacity(12);
    data.extend_from_slice(&SYSTEM_TRANSFER.to_le_bytes());
    data.extend_from_slice(&lamports.to_le_bytes());
    Instruction {
        program_id: SYSTEM_PROGRAM,
        accounts: vec![AccountMeta::new(*from, true), AccountMeta::new(*to, false)],
        data,
    }
}

/// Makes a wrapped-SOL account's amount the lamports it holds over its
/// rent: what follows a transfer of lamports into it.
pub fn sync_native(token_program: &Address, account: &Address) -> Instruction {
    Instruction {
        program_id: *token_program,
        accounts: vec![AccountMeta::new(*account, false)],
        data: vec![SYNC_NATIVE],
    }
}

/// Closes a token account: its lamports, rent included, go to
/// `destination`. `owner` signs.
pub fn close_account(
    token_program: &Address,
    account: &Address,
    destination: &Address,
    owner: &Address,
) -> Instruction {
    Instruction {
        program_id: *token_program,
        accounts: vec![
            AccountMeta::new(*account, false),
            AccountMeta::new(*destination, false),
            AccountMeta::new_readonly(*owner, true),
        ],
        data: vec![CLOSE_ACCOUNT],
    }
}

/// The compute units a transaction may burn.
pub fn compute_unit_limit(units: u32) -> Instruction {
    let mut data = vec![SET_COMPUTE_UNIT_LIMIT];
    data.extend_from_slice(&units.to_le_bytes());
    Instruction {
        program_id: COMPUTE_BUDGET_PROGRAM,
        accounts: Vec::new(),
        data,
    }
}

/// The price of a compute unit, in millionths of a lamport.
pub fn compute_unit_price(micro_lamports: u64) -> Instruction {
    let mut data = vec![SET_COMPUTE_UNIT_PRICE];
    data.extend_from_slice(&micro_lamports.to_le_bytes());
    Instruction {
        program_id: COMPUTE_BUDGET_PROGRAM,
        accounts: Vec::new(),
        data,
    }
}

/// The bytes of accounts a legacy or version 0 transaction may load
/// ([`crate::budget::loaded_bytes`]). A version 1 transaction says it in
/// its header.
pub fn loaded_accounts_data_size_limit(bytes: u32) -> Instruction {
    let mut data = vec![SET_LOADED_ACCOUNTS_DATA_SIZE_LIMIT];
    data.extend_from_slice(&bytes.to_le_bytes());
    Instruction {
        program_id: COMPUTE_BUDGET_PROGRAM,
        accounts: Vec::new(),
        data,
    }
}

/// **The compute budget of a legacy or v0 transaction**: its limit, and
/// with a priority fee the price that makes the fee on that limit, rounded
/// down to a millionth of a lamport. A v1 transaction carries both in its
/// header ([`crate::wire::Config`]): there these instructions set nothing.
pub fn compute_budget(units: u32, priority_fee_lamports: u64) -> Vec<Instruction> {
    let mut out = vec![compute_unit_limit(units)];
    if priority_fee_lamports > 0 && units > 0 {
        let price = u128::from(priority_fee_lamports) * 1_000_000 / u128::from(units);
        out.push(compute_unit_price(u64::try_from(price).unwrap_or(u64::MAX)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// (address, signs, writable) of every account, in order.
    fn metas(ix: &Instruction) -> Vec<(Address, bool, bool)> {
        ix.accounts
            .iter()
            .map(|m| (m.pubkey, m.is_signer, m.is_writable))
            .collect()
    }

    /// A source that holds one account, or knows one address is not on
    /// chain, and holds nothing else.
    struct One(Address, Held);

    impl Accounts for One {
        fn get(&self, key: &Address) -> Held {
            if *key == self.0 {
                self.1.clone()
            } else {
                Held::NotHeld
            }
        }
    }

    /// A token account of `owner` for `mint`, as `token_program` writes
    /// one: the mint, the owner, the state at byte 108, and under
    /// Token-2022 the byte that says "account" and the extension an
    /// associated account carries.
    fn token_account_of(owner: &Address, mint: &Address, token_program: &Address) -> Vec<u8> {
        let mut data = vec![0u8; 165];
        data[..32].copy_from_slice(mint.as_ref());
        data[32..64].copy_from_slice(owner.as_ref());
        data[108] = 1;
        if *token_program == TOKEN_2022_PROGRAM {
            data.extend_from_slice(&[2, 7, 0, 0, 0]);
        }
        data
    }

    fn held(owner: Address, data: Vec<u8>) -> Held {
        Held::Present(dad_venue::Account {
            data: std::sync::Arc::from(data),
            owner,
            lamports: 2_039_280,
        })
    }

    /// The six accounts the associated token program reads, in its order,
    /// under either token program; the account is the one the chain
    /// derives, and the creation carries its address's bump.
    #[test]
    fn an_associated_account_is_created_if_it_is_not_there() {
        let (payer, owner) = (key(1), key(2));
        for token_program in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
            let (ix, creation) =
                create_associated_account(&payer, &owner, &WRAPPED_SOL_MINT, &token_program, &())
                    .unwrap();
            let (account, bump) =
                pda::ata_with_bump(&owner, &token_program, &WRAPPED_SOL_MINT).unwrap();
            // The first address tried is the account's under the token
            // program, the third under Token-2022.
            assert_eq!(creation.bump(), bump);
            assert_eq!(
                bump,
                if token_program == TOKEN_PROGRAM {
                    255
                } else {
                    253
                }
            );
            assert_eq!(
                ix.program_id.to_string(),
                "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL"
            );
            assert_eq!(ix.data, [1]);
            assert_eq!(
                metas(&ix),
                vec![
                    (payer, true, true),
                    (account, false, true),
                    (owner, false, false),
                    (WRAPPED_SOL_MINT, false, false),
                    (SYSTEM_PROGRAM, false, false),
                    (token_program, false, false),
                ]
            );
        }
    }

    /// **The creation is read off what the caller holds at the account's
    /// address, with the instruction**: found where the token program's
    /// account there is the owner's of the mint, made where the chain has
    /// nothing, and the most a creation burns where lamports are there
    /// and no account, or the caller does not hold the address. The
    /// instruction is the same whatever is there.
    #[test]
    fn a_creation_is_read_off_what_the_caller_holds_with_its_instruction() {
        let (payer, owner, mint) = (key(1), key(2), key(3));
        for token_program in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
            let (account, bump) = pda::ata_with_bump(&owner, &token_program, &mint).unwrap();
            let on = |held: Held| {
                create_associated_account(
                    &payer,
                    &owner,
                    &mint,
                    &token_program,
                    &One(account, held),
                )
            };
            let (made, funded) = (
                Creation::Made {
                    bump,
                    token_program,
                },
                Creation::Funded {
                    bump,
                    token_program,
                },
            );
            let its_own = token_account_of(&owner, &mint, &token_program);
            let (instruction, found) = on(held(token_program, its_own.clone())).unwrap();
            assert_eq!(found, Creation::Found { bump });
            assert_eq!(on(Held::Absent), Some((instruction.clone(), made)));
            assert_eq!(on(Held::NotHeld), Some((instruction.clone(), funded)));
            // Lamports somebody sent to the address: the system
            // program's account, with no data.
            assert_eq!(
                on(held(SYSTEM_PROGRAM, Vec::new())),
                Some((instruction.clone(), funded))
            );
            // A frozen account is the account all the same.
            let mut frozen = its_own.clone();
            frozen[108] = 2;
            assert_eq!(
                on(held(token_program, frozen)),
                Some((instruction, Creation::Found { bump }))
            );
            // What is not known is never declared under what is.
            assert!(funded.units() > made.units() && made.units() > found.units());
        }
    }

    /// **No instruction where the one there is would fail on chain**: an
    /// account of the token program at the address that is not the
    /// owner's token account of the mint, or an account of any other
    /// program than the system program. The associated token program
    /// refuses each (another owner, another mint, an account never
    /// initialized, an owner that is no token program's).
    #[test]
    fn no_creation_is_built_on_what_the_program_would_refuse() {
        let (payer, owner, mint) = (key(1), key(2), key(3));
        for token_program in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
            let other = if token_program == TOKEN_PROGRAM {
                TOKEN_2022_PROGRAM
            } else {
                TOKEN_PROGRAM
            };
            let account = pda::ata(&owner, &token_program, &mint).unwrap();
            let on = |held: Held| {
                create_associated_account(
                    &payer,
                    &owner,
                    &mint,
                    &token_program,
                    &One(account, held),
                )
            };
            let its_own = token_account_of(&owner, &mint, &token_program);
            assert!(on(held(token_program, its_own.clone())).is_some());
            // Another owner's, and another mint's.
            let others = token_account_of(&key(9), &mint, &token_program);
            assert_eq!(on(held(token_program, others)), None);
            let of_another = token_account_of(&owner, &key(9), &token_program);
            assert_eq!(on(held(token_program, of_another)), None);
            // Never initialized: the token program's, and all zeros.
            assert_eq!(on(held(token_program, vec![0; its_own.len()])), None);
            // The same bytes under the other token program, and under a
            // program that is neither.
            assert_eq!(on(held(other, its_own.clone())), None);
            assert_eq!(on(held(key(8), its_own)), None);
        }
    }

    #[test]
    fn a_transfer_is_the_system_programs() {
        let ix = transfer(&key(1), &key(2), 0x0102_0304_0506_0708);
        assert_eq!(ix.program_id, SYSTEM_PROGRAM);
        assert_eq!(
            ix.program_id.to_string(),
            "11111111111111111111111111111111"
        );
        assert_eq!(ix.data, [2, 0, 0, 0, 8, 7, 6, 5, 4, 3, 2, 1]);
        assert_eq!(
            metas(&ix),
            vec![(key(1), true, true), (key(2), false, true)]
        );
    }

    #[test]
    fn wrapped_sol_is_synced_and_an_account_is_closed() {
        let ix = sync_native(&TOKEN_PROGRAM, &key(3));
        assert_eq!(
            (ix.program_id, ix.data.as_slice()),
            (TOKEN_PROGRAM, &[17u8][..])
        );
        assert_eq!(metas(&ix), vec![(key(3), false, true)]);
        let ix = close_account(&TOKEN_2022_PROGRAM, &key(3), &key(4), &key(5));
        assert_eq!(
            (ix.program_id, ix.data.as_slice()),
            (TOKEN_2022_PROGRAM, &[9u8][..])
        );
        assert_eq!(
            metas(&ix),
            vec![
                (key(3), false, true),
                (key(4), false, true),
                (key(5), true, false)
            ]
        );
    }

    /// The limit always; the price only with a fee, and so that the fee on
    /// the limit is the one asked, rounded down.
    #[test]
    fn the_compute_budget_is_a_limit_and_a_price() {
        let ixs = compute_budget(300_000, 100_000);
        assert_eq!(ixs.len(), 2);
        for ix in &ixs {
            assert_eq!(
                ix.program_id.to_string(),
                "ComputeBudget111111111111111111111111111111"
            );
            assert!(ix.accounts.is_empty());
        }
        assert_eq!(ixs[0].data, [2, 0xE0, 0x93, 0x04, 0x00]);
        // 100,000 lamports on 300,000 units: 333,333 millionths a unit.
        assert_eq!(ixs[1].data[0], 3);
        assert_eq!(ixs[1].data[1..], 333_333u64.to_le_bytes());
        assert_eq!(
            compute_budget(300_000, 0),
            vec![compute_unit_limit(300_000)]
        );
        assert_eq!(compute_budget(0, 5), vec![compute_unit_limit(0)]);
        // One lamport is a fee: three millionths a unit on 300,000 units.
        assert_eq!(compute_budget(300_000, 1)[1], compute_unit_price(3));
        // A million lamports on one unit: a million million millionths.
        assert_eq!(
            compute_budget(1, 1_000_000)[1],
            compute_unit_price(1_000_000_000_000)
        );
        // A price past a u64 is the largest there is.
        assert_eq!(compute_budget(1, u64::MAX)[1], compute_unit_price(u64::MAX));
        assert_eq!(compute_unit_price(7).data, [3, 7, 0, 0, 0, 0, 0, 0, 0]);
        let loaded = loaded_accounts_data_size_limit(0x0102_0304);
        assert_eq!(loaded.program_id, COMPUTE_BUDGET_PROGRAM);
        assert!(loaded.accounts.is_empty());
        assert_eq!(loaded.data, [4, 4, 3, 2, 1]);
    }
}
