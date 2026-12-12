//! The venue call, builtins, fee transfer, and System instructions used to initialize
//! the config. No account-data borrow may cross an unchecked invocation.

use core::mem::MaybeUninit;
use core::slice::from_raw_parts;

use dad_wire::consts::{
    CONFIG_SEED, META_INDEX_MASK, META_SIGNER, META_WRITABLE, SYSTEM_IX_TRANSFER, SYSTEM_PROGRAM,
    TOKEN_IX_SYNC_NATIVE, TOKEN_IX_TRANSFER_CHECKED, TOKEN_IX_UNWRAP_LAMPORTS, TOKEN_PROGRAM,
};
use dad_wire::SwapError::{self, AccountIndexOutOfRange};
use pinocchio::cpi::{invoke_signed_unchecked, invoke_unchecked, CpiAccount, Seed, Signer};
use pinocchio::instruction::{InstructionAccount, InstructionView};
use pinocchio::{AccountView, Address};

use crate::acct::as_address;
use crate::heap::CpiArea;

const SYSTEM_IX_ASSIGN: u32 = 1;
const SYSTEM_IX_ALLOCATE: u32 = 8;

/// Build the venue instruction from validated account indices and privileges.
#[inline(never)]
pub fn venue(
    accounts: &[AccountView],
    program_id: &[u8; 32],
    metas: &[u8],
    data: &[u8],
    area: &mut CpiArea,
) -> Result<(), SwapError> {
    let n = metas.len();
    let ixp = area.ix.as_mut_ptr() as *mut InstructionAccount;
    let accp = area.acc.as_mut_ptr() as *mut MaybeUninit<CpiAccount>;
    for (k, &m) in metas.iter().enumerate().take(area.ix.len()) {
        let a = accounts
            .get((m & META_INDEX_MASK) as usize)
            .ok_or(AccountIndexOutOfRange)?;
        // SAFETY: k is below both arrays’ capacity. heap asserts the element layouts.

        unsafe {
            ixp.add(k).write(InstructionAccount::new(
                a.address(),
                m & META_WRITABLE != 0,
                m & META_SIGNER != 0,
            ));
            CpiAccount::init_from_account_view(a, &mut *accp.add(k));
        }
    }
    let n = n.min(area.ix.len());
    // SAFETY: The first n elements of each array have been initialized.
    let (ix_accounts, infos) = unsafe {
        (
            from_raw_parts(ixp as *const InstructionAccount, n),
            from_raw_parts(accp as *const CpiAccount, n),
        )
    };
    let ix = InstructionView {
        program_id: as_address(program_id),
        data,
        accounts: ix_accounts,
    };
    // SAFETY: No borrow of any CPI account data is live.
    unsafe { invoke_unchecked(&ix, infos) };
    Ok(())
}

/// Unwrap the requested amount of wrapped SOL (SPEC §4.8).
#[inline(never)]
pub fn unwrap_wsol(src: &AccountView, payer: &AccountView, amount: u64) {
    let mut data = [0u8; 10];
    data[0] = TOKEN_IX_UNWRAP_LAMPORTS;
    data[1] = 1;
    data[2..].copy_from_slice(&amount.to_le_bytes());
    let metas = [
        InstructionAccount::writable(src.address()),
        InstructionAccount::writable(payer.address()),
        InstructionAccount::readonly_signer(payer.address()),
    ];
    let infos = [CpiAccount::from(src), CpiAccount::from(payer)];
    let ix = InstructionView {
        program_id: as_address(&TOKEN_PROGRAM),
        data: &data,
        accounts: &metas,
    };
    // SAFETY: No borrow of any CPI account data is live.
    unsafe { invoke_unchecked(&ix, &infos) };
}

#[inline(never)]
pub fn system_transfer(from: &AccountView, to: &AccountView, lamports: u64) {
    let mut data = [0u8; 12];
    data[..4].copy_from_slice(&SYSTEM_IX_TRANSFER.to_le_bytes());
    data[4..].copy_from_slice(&lamports.to_le_bytes());
    let metas = [
        InstructionAccount::writable_signer(from.address()),
        InstructionAccount::writable(to.address()),
    ];
    let infos = [CpiAccount::from(from), CpiAccount::from(to)];
    let ix = InstructionView {
        program_id: as_address(&SYSTEM_PROGRAM),
        data: &data,
        accounts: &metas,
    };
    // SAFETY: No borrow of any CPI account data is live.
    unsafe { invoke_unchecked(&ix, &infos) };
}

/// Wrap SOL with a System transfer followed by SyncNative.
#[inline(never)]
pub fn wrap_sol(payer: &AccountView, dst: &AccountView, amount: u64) {
    system_transfer(payer, dst, amount);
    let data = [TOKEN_IX_SYNC_NATIVE];
    let metas = [InstructionAccount::writable(dst.address())];
    let infos = [CpiAccount::from(dst)];
    let ix = InstructionView {
        program_id: as_address(&TOKEN_PROGRAM),
        data: &data,
        accounts: &metas,
    };
    // SAFETY: No borrow of any CPI account data is live.
    unsafe { invoke_unchecked(&ix, &infos) };
}

/// Transfer the integrator fee (SPEC §8).
#[inline(never)]
pub fn transfer_checked(
    token_program: &[u8; 32],
    from: &AccountView,
    mint: &AccountView,
    to: &AccountView,
    payer: &AccountView,
    amount: u64,
    decimals: u8,
) {
    let mut data = [0u8; 10];
    data[0] = TOKEN_IX_TRANSFER_CHECKED;
    data[1..9].copy_from_slice(&amount.to_le_bytes());
    data[9] = decimals;
    let metas = [
        InstructionAccount::writable(from.address()),
        InstructionAccount::readonly(mint.address()),
        InstructionAccount::writable(to.address()),
        InstructionAccount::readonly_signer(payer.address()),
    ];
    let infos = [
        CpiAccount::from(from),
        CpiAccount::from(mint),
        CpiAccount::from(to),
        CpiAccount::from(payer),
    ];
    let ix = InstructionView {
        program_id: as_address(token_program),
        data: &data,
        accounts: &metas,
    };
    // SAFETY: No borrow of any CPI account data is live.
    unsafe { invoke_unchecked(&ix, &infos) };
}

fn config_signed(config: &AccountView, data: &[u8], bump: u8) {
    let metas = [InstructionAccount::writable_signer(config.address())];
    let infos = [CpiAccount::from(config)];
    let ix = InstructionView {
        program_id: as_address(&SYSTEM_PROGRAM),
        data,
        accounts: &metas,
    };
    let bump = [bump];
    let seeds = [Seed::from(CONFIG_SEED), Seed::from(&bump)];
    let signer = Signer::from(&seeds);
    // SAFETY: No borrow of the config data is live.
    unsafe { invoke_signed_unchecked(&ix, &infos, &[signer]) };
}

#[inline(never)]
pub fn allocate_config(config: &AccountView, space: u64, bump: u8) {
    let mut data = [0u8; 12];
    data[..4].copy_from_slice(&SYSTEM_IX_ALLOCATE.to_le_bytes());
    data[4..].copy_from_slice(&space.to_le_bytes());
    config_signed(config, &data, bump);
}

#[inline(never)]
pub fn assign_config(config: &AccountView, owner: &Address, bump: u8) {
    let mut data = [0u8; 36];
    data[..4].copy_from_slice(&SYSTEM_IX_ASSIGN.to_le_bytes());
    data[4..].copy_from_slice(owner.as_ref());
    config_signed(config, &data, bump);
}
