//! **A test-only venue for the `swap` program's proofs.** A deterministic
//! venue whose behaviour is chosen by the first byte of its data, the
//! "variant". It serves the hostile matrix, the relative bounds, the
//! patches, the compute grid, the frozen corpus and the native legs.
//!
//! It is never given a row in a real deploy's config. It is a test tool:
//! no optimisation, one branch per variant, and anything the test did not
//! set up right ends in an error of its own (`0x5750_xxxx`, "WP"), never
//! in half an effect.
//!
//! There is one pool per program: the authority is the PDA `[b"pool"]`
//! under the program id the stub is loaded at, so the same ELF loaded at
//! two ids makes two distinct venues (two config rows, two sets of rules).
#![no_std]

use core::mem::MaybeUninit;

use pinocchio::{
    cpi::{invoke_signed, invoke_signed_unchecked, CpiAccount, Seed, Signer},
    error::ProgramError,
    instruction::{InstructionAccount, InstructionView},
    no_allocator, nostd_panic_handler, program_entrypoint, AccountView, Address, ProgramResult,
};

program_entrypoint!(process, 64);
no_allocator!();
nostd_panic_handler!();

// ---------------------------------------------------------------------------
// Variants (data[0])
// ---------------------------------------------------------------------------

/// The honest swap: takes `amount`, pays `⌊amount·num/den⌋`, honours `min_out`.
pub const HONEST: u8 = 0;
/// Pays `extra` less than the honest swap (and checks `min_out` on what it pays).
pub const GIVE_LESS: u8 = 1;
/// Takes `amount + extra`, pays as the honest swap does on `amount`.
pub const CONSUME_MORE: u8 = 2;
/// Honest, then moves `extra` from `extras[0]` (another token account of
/// the user's, of the input mint) to `vault_in`, with the user's signature.
pub const TOUCH_UNDECLARED: u8 = 3;
/// Takes 90 % of `amount` (rounded down) and pays on that.
pub const PARTIAL_FILL: u8 = 4;
/// Honest, then a CPI to `extras[0]` with the accounts `extras[1..]`
/// (privileges as received) and the tail as data.
pub const REENTER: u8 = 5;
/// Honest, then `Approve(user_src, delegate = pool, extra)` signed by the user.
pub const APPROVE: u8 = 6;
/// Honest, then `SetAuthority(user_dst, CloseAccount, pool)`.
pub const SET_CLOSE_AUTHORITY: u8 = 7;
/// Honest, then `SetAuthority(user_src, AccountOwner, pool)`.
pub const SET_OWNER: u8 = 8;
/// Honest, then System `Assign(user → this program)`.
pub const ASSIGN_PAYER: u8 = 9;
/// Honest, then System `Allocate(user, extra bytes)`.
pub const ALLOCATE_PAYER: u8 = 10;
/// Honest, then System `TransferWithSeed(extras[0] → vault_in, extra)`,
/// base the user, seed the tail, owner System.
pub const TRANSFER_WITH_SEED: u8 = 11;
/// Honest, then `FreezeAccount(user_dst)` signed by the pool (the freeze
/// authority of the output mint).
pub const FREEZE: u8 = 12;
/// Honest, without ever looking at `min_out`.
pub const IGNORE_MIN_OUT: u8 = 13;
/// Takes `amount`, pays `extra`: the output does not depend on the input,
/// and the work is the same at every size (the compute grid).
pub const CONSTANT_COST: u8 = 14;
/// Honest, then increments the u64 counter at `extras[0].data[0..8]` (an
/// account of the stub's): the target of `DATA_CHANGED`.
pub const MUTATE: u8 = 15;
/// As `MUTATE` without writing: `DATA_CHANGED` must see nothing.
pub const NO_MUTATE: u8 = 16;
/// Honest, then System `CreateAccount` of `extras[0]` (the stub's PDA
/// `[b"nascent", user]`), paid by the user: `extra` lamports, the tail's
/// `u64` bytes, owner the stub. The rent of an account born in the CPI.
pub const CREATE_NASCENT: u8 = 17;
/// Takes `amount`, gives `extra` back to `user_src`, pays on `amount − extra`.
pub const REFUND_TO_SRC: u8 = 18;
/// Exact-out: `amount` is the output wanted and `min_out` the input cap;
/// takes `⌈amount·den/num⌉`.
pub const EXACT_OUT: u8 = 19;
/// Fails at once with [`ERR_FAIL`], before looking at the accounts.
pub const FAIL: u8 = 20;
/// Honest, then System `AssignWithSeed(extras[0] → this program)`, base
/// the user, seed the tail: `extras[0]` is `create_with_seed(user, tail,
/// this program)`, a System account of the user's that passes to us
/// without a lamport moving.
pub const ASSIGN_WITH_SEED: u8 = 21;
/// Honest, then System `AllocateWithSeed(extras[0], extra bytes, owner
/// System)`, base the user, seed the tail: `extras[0]` is
/// `create_with_seed(user, tail, System)`, and stays System's with data.
pub const ALLOCATE_WITH_SEED: u8 = 22;
/// Pays `extra` less than the honest swap (as `GIVE_LESS`, `min_out` on
/// what it pays), then `SyncNative(user_dst)` on the output token program:
/// the destination's unsynced lamports become amount without a lamport
/// moving. With `extra == 0` it is the honest delivery followed by a
/// `SyncNative`.
pub const SYNC_NATIVE: u8 = 23;

// ---------------------------------------------------------------------------
// Data: [variant u8][amount u64 @1][min_out u64 @9][num u32 @17][den u32 @21]
//       [extra u64 @25] (33 B) + tail
// ---------------------------------------------------------------------------

pub const OFF_AMOUNT: usize = 1;
pub const OFF_MIN_OUT: usize = 9;
pub const OFF_NUM: usize = 17;
pub const OFF_DEN: usize = 21;
pub const OFF_EXTRA: usize = 25;
pub const HEADER_LEN: usize = 33;

// ---------------------------------------------------------------------------
// Errors: "WP" (0x5750) + n, apart from `swap`'s (0x5357) and the builtins'
// ---------------------------------------------------------------------------

/// The output is under `min_out`.
pub const ERR_MIN_OUT: u32 = 0x5750_0001;
/// The `FAIL` variant.
pub const ERR_FAIL: u32 = 0x5750_0002;
/// Short data, `den == 0`, an unknown variant, an account that overflows.
pub const ERR_BAD_DATA: u32 = 0x5750_0003;
/// Accounts missing or wrong: the authority is not the PDA, a native vault
/// is not the stub's, a state account is not writable.
pub const ERR_BAD_ACCOUNTS: u32 = 0x5750_0004;
/// Exact-out: the input needed is over the cap.
pub const ERR_MAX_IN: u32 = 0x5750_0005;
/// A native vault does not hold the lamports to pay.
pub const ERR_LIQUIDITY: u32 = 0x5750_0006;

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

const USER: usize = 0;
const USER_SRC: usize = 1;
const USER_DST: usize = 2;
const VAULT_IN: usize = 3;
const VAULT_OUT: usize = 4;
const POOL: usize = 5;
const TP_IN: usize = 6;
const TP_OUT: usize = 7;
const MINT_IN: usize = 8;
const MINT_OUT: usize = 9;
/// The fixed accounts; the `extras` follow. Account 10 is the System
/// program: the stub does not read it, but a CPI needs the called program's
/// account among the instruction's.
pub const N_FIXED: usize = 11;

pub const POOL_SEED: &[u8] = b"pool";
pub const NASCENT_SEED: &[u8] = b"nascent";

const SYSTEM: Address = Address::new_from_array([0; 32]);
/// `TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb`: with this program the
/// transfer is `TransferChecked` (the mint and its decimals), with any
/// other it is `Transfer`.
const TOKEN_2022: Address = Address::new_from_array([
    6, 221, 246, 225, 238, 117, 143, 222, 24, 66, 93, 188, 228, 108, 205, 218, 182, 26, 252, 77,
    131, 185, 13, 39, 254, 189, 249, 40, 216, 161, 139, 252,
]);

/// Token: `Transfer`, `Approve`, `SetAuthority`, `FreezeAccount`,
/// `TransferChecked`, `SyncNative`. `AuthorityType`: 2 `AccountOwner`, 3
/// `CloseAccount`.
const TOKEN_TRANSFER: u8 = 3;
const TOKEN_APPROVE: u8 = 4;
const TOKEN_SET_AUTHORITY: u8 = 6;
const TOKEN_FREEZE: u8 = 10;
const TOKEN_TRANSFER_CHECKED: u8 = 12;
const TOKEN_SYNC_NATIVE: u8 = 17;
const AUTH_ACCOUNT_OWNER: u8 = 2;
const AUTH_CLOSE_ACCOUNT: u8 = 3;

/// System: u32 LE discriminants.
const SYS_CREATE_ACCOUNT: u8 = 0;
const SYS_ASSIGN: u8 = 1;
const SYS_TRANSFER: u8 = 2;
const SYS_ALLOCATE: u8 = 8;
const SYS_ALLOCATE_WITH_SEED: u8 = 9;
const SYS_ASSIGN_WITH_SEED: u8 = 10;
const SYS_TRANSFER_WITH_SEED: u8 = 11;

/// A `create_with_seed` seed is at most 32 bytes (as for PDAs).
const MAX_SEED_LEN: usize = 32;
/// `REENTER`'s CPI: at most as many accounts as the entrypoint reads.
const MAX_REENTER_ACCOUNTS: usize = 64;

#[inline(always)]
fn err(code: u32) -> ProgramError {
    ProgramError::Custom(code)
}

/// The data's header.
struct Data<'a> {
    variant: u8,
    amount: u64,
    min_out: u64,
    num: u32,
    den: u32,
    extra: u64,
    tail: &'a [u8],
}

fn u64_at(d: &[u8], off: usize) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&d[off..off + 8]);
    u64::from_le_bytes(b)
}

fn u32_at(d: &[u8], off: usize) -> u32 {
    let mut b = [0u8; 4];
    b.copy_from_slice(&d[off..off + 4]);
    u32::from_le_bytes(b)
}

impl<'a> Data<'a> {
    fn parse(d: &'a [u8]) -> Result<Data<'a>, ProgramError> {
        if d.len() < HEADER_LEN {
            return Err(err(ERR_BAD_DATA));
        }
        Ok(Data {
            variant: d[0],
            amount: u64_at(d, OFF_AMOUNT),
            min_out: u64_at(d, OFF_MIN_OUT),
            num: u32_at(d, OFF_NUM),
            den: u32_at(d, OFF_DEN),
            extra: u64_at(d, OFF_EXTRA),
            tail: &d[HEADER_LEN..],
        })
    }

    /// `⌊x·num/den⌋` in u128: the pool's price. `den == 0` or a result
    /// past u64 ⇒ `ERR_BAD_DATA`.
    fn quote(&self, x: u64) -> Result<u64, ProgramError> {
        if self.den == 0 {
            return Err(err(ERR_BAD_DATA));
        }
        let q = x as u128 * self.num as u128 / self.den as u128;
        u64::try_from(q).map_err(|_| err(ERR_BAD_DATA))
    }
}

pub fn process(program_id: &Address, accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    let d = Data::parse(data)?;
    if d.variant == FAIL {
        return Err(err(ERR_FAIL));
    }
    if accounts.len() < N_FIXED {
        return Err(err(ERR_BAD_ACCOUNTS));
    }
    let bump = pool_bump(program_id, &accounts[POOL])?;
    let (fixed, extras) = accounts.split_at(N_FIXED);
    let s = Venue {
        a: fixed,
        extras,
        program_id,
        bump,
    };
    let quoted = || d.quote(d.amount);
    match d.variant {
        HONEST => s.trade(d.amount, quoted()?, Some(d.min_out)),
        GIVE_LESS => s.trade(d.amount, quoted()?.saturating_sub(d.extra), Some(d.min_out)),
        CONSUME_MORE => {
            let take = d.amount.checked_add(d.extra).ok_or(err(ERR_BAD_DATA))?;
            s.trade(take, quoted()?, Some(d.min_out))
        }
        PARTIAL_FILL => {
            // u128: `amount · 9` does not overflow, and the quotient fits a u64.
            let take = (d.amount as u128 * 9 / 10) as u64;
            s.trade(take, d.quote(take)?, Some(d.min_out))
        }
        IGNORE_MIN_OUT => s.trade(d.amount, quoted()?, None),
        CONSTANT_COST => s.trade(d.amount, d.extra, Some(d.min_out)),
        REFUND_TO_SRC => {
            let kept = d.amount.checked_sub(d.extra).ok_or(err(ERR_BAD_DATA))?;
            let out = d.quote(kept)?;
            if out < d.min_out {
                return Err(err(ERR_MIN_OUT));
            }
            s.take_in(d.amount)?;
            s.refund(d.extra)?;
            s.pay_out(out)
        }
        EXACT_OUT => {
            if d.num == 0 {
                return Err(err(ERR_BAD_DATA));
            }
            let need = (d.amount as u128 * d.den as u128).div_ceil(d.num as u128);
            let need = u64::try_from(need).map_err(|_| err(ERR_BAD_DATA))?;
            if need > d.min_out {
                return Err(err(ERR_MAX_IN));
            }
            s.take_in(need)?;
            s.pay_out(d.amount)
        }
        SYNC_NATIVE => {
            s.trade(d.amount, quoted()?.saturating_sub(d.extra), Some(d.min_out))?;
            s.sync_native()
        }
        TOUCH_UNDECLARED | REENTER | APPROVE | SET_CLOSE_AUTHORITY | SET_OWNER | ASSIGN_PAYER
        | ALLOCATE_PAYER | TRANSFER_WITH_SEED | FREEZE | MUTATE | NO_MUTATE | CREATE_NASCENT
        | ASSIGN_WITH_SEED | ALLOCATE_WITH_SEED => {
            // The honest swap BEFORE the attack: the attack has to sit beside a
            // swap that, alone, would pass every rate and box check.
            s.trade(d.amount, quoted()?, Some(d.min_out))?;
            s.attack(&d)
        }
        _ => Err(err(ERR_BAD_DATA)),
    }
}

/// The pool PDA's bump; account 5 must be that PDA.
fn pool_bump(program_id: &Address, pool: &AccountView) -> Result<u8, ProgramError> {
    let (key, bump) = find_pda(&[POOL_SEED], program_id)?;
    if &key != pool.address() {
        return Err(err(ERR_BAD_ACCOUNTS));
    }
    Ok(bump)
}

/// `find_program_address` exists on SBF only (a syscall); on the host the
/// stub does not run, it only compiles.
#[cfg(target_os = "solana")]
fn find_pda(seeds: &[&[u8]], program_id: &Address) -> Result<(Address, u8), ProgramError> {
    Address::try_find_program_address(seeds, program_id).ok_or(err(ERR_BAD_ACCOUNTS))
}

#[cfg(not(target_os = "solana"))]
fn find_pda(seeds: &[&[u8]], program_id: &Address) -> Result<(Address, u8), ProgramError> {
    core::hint::black_box((seeds, program_id));
    Err(err(ERR_BAD_ACCOUNTS))
}

struct Venue<'a> {
    a: &'a [AccountView],
    extras: &'a [AccountView],
    program_id: &'a Address,
    bump: u8,
}

impl Venue<'_> {
    /// A side is native when the user's account is the user itself.
    fn native(&self, side: usize) -> bool {
        self.a[side].address() == self.a[USER].address()
    }

    fn extra(&self, i: usize) -> Result<&AccountView, ProgramError> {
        self.extras.get(i).ok_or(err(ERR_BAD_ACCOUNTS))
    }

    /// The swap: `min_out` is checked BEFORE anything moves, as a real
    /// venue computes, compares, then transfers.
    fn trade(&self, take: u64, out: u64, min_out: Option<u64>) -> ProgramResult {
        if let Some(m) = min_out {
            if out < m {
                return Err(err(ERR_MIN_OUT));
            }
        }
        self.take_in(take)?;
        self.pay_out(out)
    }

    /// `user_src → vault_in`, signed by the user: System `Transfer` if the
    /// input is native, a token transfer otherwise.
    fn take_in(&self, amount: u64) -> ProgramResult {
        if amount == 0 {
            return Ok(());
        }
        if self.native(USER_SRC) {
            return self.system_transfer(&self.a[USER], &self.a[VAULT_IN], amount);
        }
        self.token_transfer(
            TP_IN,
            &self.a[USER_SRC],
            MINT_IN,
            &self.a[VAULT_IN],
            &self.a[USER],
            amount,
            false,
        )
    }

    /// `vault_out → user_dst`: signed by the pool if it is a token account,
    /// direct lamports if native (the vault is the stub's, the user receives).
    fn pay_out(&self, amount: u64) -> ProgramResult {
        if amount == 0 {
            return Ok(());
        }
        if self.native(USER_DST) {
            return self.lamports_out(VAULT_OUT, USER_DST, amount);
        }
        self.token_transfer(
            TP_OUT,
            &self.a[VAULT_OUT],
            MINT_OUT,
            &self.a[USER_DST],
            &self.a[POOL],
            amount,
            true,
        )
    }

    /// `vault_in → user_src`: what a partial fill gives back.
    fn refund(&self, amount: u64) -> ProgramResult {
        if amount == 0 {
            return Ok(());
        }
        if self.native(USER_SRC) {
            return self.lamports_out(VAULT_IN, USER_SRC, amount);
        }
        self.token_transfer(
            TP_IN,
            &self.a[VAULT_IN],
            MINT_IN,
            &self.a[USER_SRC],
            &self.a[POOL],
            amount,
            true,
        )
    }

    /// Lamports from a vault of the stub's to any account: the stub can debit
    /// only its own accounts, and credit any writable one.
    fn lamports_out(&self, vault: usize, to: usize, amount: u64) -> ProgramResult {
        let mut v = self.a[vault].clone();
        if !v.owned_by(self.program_id) {
            return Err(err(ERR_BAD_ACCOUNTS));
        }
        let left = v.lamports().checked_sub(amount).ok_or(err(ERR_LIQUIDITY))?;
        v.set_lamports(left);
        let mut t = self.a[to].clone();
        let got = t.lamports().checked_add(amount).ok_or(err(ERR_BAD_DATA))?;
        t.set_lamports(got);
        Ok(())
    }

    /// `Transfer` (Token) or `TransferChecked` (Token-2022, with the mint
    /// and its decimals), on the side's token program. With the pool as the
    /// authority it signs with the PDA's seeds.
    #[allow(clippy::too_many_arguments)]
    fn token_transfer(
        &self,
        tp: usize,
        from: &AccountView,
        mint: usize,
        to: &AccountView,
        authority: &AccountView,
        amount: u64,
        pool_signs: bool,
    ) -> ProgramResult {
        let program = self.a[tp].address();
        let mint = &self.a[mint];
        if program == &TOKEN_2022 {
            let decimals = decimals(mint)?;
            let mut d = [0u8; 10];
            d[0] = TOKEN_TRANSFER_CHECKED;
            d[1..9].copy_from_slice(&amount.to_le_bytes());
            d[9] = decimals;
            let metas = [
                InstructionAccount::writable(from.address()),
                InstructionAccount::readonly(mint.address()),
                InstructionAccount::writable(to.address()),
                InstructionAccount::readonly_signer(authority.address()),
            ];
            self.call(
                program,
                &metas,
                &[from, mint, to, authority],
                &d,
                pool_signs,
            )
        } else {
            let mut d = [0u8; 9];
            d[0] = TOKEN_TRANSFER;
            d[1..9].copy_from_slice(&amount.to_le_bytes());
            let metas = [
                InstructionAccount::writable(from.address()),
                InstructionAccount::writable(to.address()),
                InstructionAccount::readonly_signer(authority.address()),
            ];
            self.call(program, &metas, &[from, to, authority], &d, pool_signs)
        }
    }

    /// System `Transfer`, signed by `from` (the user).
    fn system_transfer(&self, from: &AccountView, to: &AccountView, amount: u64) -> ProgramResult {
        let mut d = [0u8; 12];
        d[0] = SYS_TRANSFER;
        d[4..12].copy_from_slice(&amount.to_le_bytes());
        let metas = [
            InstructionAccount::writable_signer(from.address()),
            InstructionAccount::writable(to.address()),
        ];
        self.call(&SYSTEM, &metas, &[from, to], &d, false)
    }

    /// A CPI with fixed accounts. With `pool_signs` the pool PDA signs; the
    /// user signer needs no seeds (it signed the transaction).
    fn call<const N: usize>(
        &self,
        program: &Address,
        metas: &[InstructionAccount; N],
        views: &[&AccountView; N],
        data: &[u8],
        pool_signs: bool,
    ) -> ProgramResult {
        let ix = InstructionView {
            program_id: program,
            data,
            accounts: metas,
        };
        let bump = [self.bump];
        let seeds = [Seed::from(POOL_SEED), Seed::from(&bump)];
        let signer = Signer::from(&seeds);
        let signers: &[Signer] = if pool_signs {
            core::slice::from_ref(&signer)
        } else {
            &[]
        };
        invoke_signed(&ix, views, signers)
    }

    /// The attacks, AFTER the honest swap (see `process`).
    fn attack(&self, d: &Data<'_>) -> ProgramResult {
        let user = &self.a[USER];
        match d.variant {
            TOUCH_UNDECLARED => {
                let other = self.extra(0)?;
                self.token_transfer(
                    TP_IN,
                    other,
                    MINT_IN,
                    &self.a[VAULT_IN],
                    user,
                    d.extra,
                    false,
                )
            }
            REENTER => self.reenter(d.tail),
            APPROVE => {
                let src = &self.a[USER_SRC];
                let pool = &self.a[POOL];
                let mut data = [0u8; 9];
                data[0] = TOKEN_APPROVE;
                data[1..9].copy_from_slice(&d.extra.to_le_bytes());
                let metas = [
                    InstructionAccount::writable(src.address()),
                    InstructionAccount::readonly(pool.address()),
                    InstructionAccount::readonly_signer(user.address()),
                ];
                self.call(
                    self.a[TP_IN].address(),
                    &metas,
                    &[src, pool, user],
                    &data,
                    false,
                )
            }
            SET_CLOSE_AUTHORITY => self.set_authority(USER_DST, TP_OUT, AUTH_CLOSE_ACCOUNT),
            SET_OWNER => self.set_authority(USER_SRC, TP_IN, AUTH_ACCOUNT_OWNER),
            ASSIGN_PAYER => {
                let mut data = [0u8; 36];
                data[0] = SYS_ASSIGN;
                data[4..36].copy_from_slice(self.program_id.as_ref());
                let metas = [InstructionAccount::writable_signer(user.address())];
                self.call(&SYSTEM, &metas, &[user], &data, false)
            }
            ALLOCATE_PAYER => {
                let mut data = [0u8; 12];
                data[0] = SYS_ALLOCATE;
                data[4..12].copy_from_slice(&d.extra.to_le_bytes());
                let metas = [InstructionAccount::writable_signer(user.address())];
                self.call(&SYSTEM, &metas, &[user], &data, false)
            }
            TRANSFER_WITH_SEED => self.transfer_with_seed(d),
            ASSIGN_WITH_SEED => self.with_seed(d, SYS_ASSIGN_WITH_SEED, None, self.program_id),
            ALLOCATE_WITH_SEED => self.with_seed(d, SYS_ALLOCATE_WITH_SEED, Some(d.extra), &SYSTEM),
            FREEZE => {
                let dst = &self.a[USER_DST];
                let mint = &self.a[MINT_OUT];
                let pool = &self.a[POOL];
                let metas = [
                    InstructionAccount::writable(dst.address()),
                    InstructionAccount::readonly(mint.address()),
                    InstructionAccount::readonly_signer(pool.address()),
                ];
                self.call(
                    self.a[TP_OUT].address(),
                    &metas,
                    &[dst, mint, pool],
                    &[TOKEN_FREEZE],
                    true,
                )
            }
            MUTATE => {
                let mut st = self.extra(0)?.clone();
                if !st.owned_by(self.program_id) || !st.is_writable() || st.data_len() < 8 {
                    return Err(err(ERR_BAD_ACCOUNTS));
                }
                // SAFETY: no other borrow of this data is alive, and this
                // instruction's CPI has already returned.
                let data = unsafe { st.borrow_unchecked_mut() };
                let n = u64_at(data, 0).wrapping_add(1);
                data[..8].copy_from_slice(&n.to_le_bytes());
                Ok(())
            }
            NO_MUTATE => self.extra(0).map(|_| ()),
            CREATE_NASCENT => self.create_nascent(d),
            _ => Err(err(ERR_BAD_DATA)),
        }
    }

    /// `SetAuthority(account, kind, Some(pool))`, signed by the user (the
    /// account's owner, and its close authority until there is one).
    fn set_authority(&self, account: usize, tp: usize, kind: u8) -> ProgramResult {
        let acc = &self.a[account];
        let user = &self.a[USER];
        let mut data = [0u8; 35];
        data[0] = TOKEN_SET_AUTHORITY;
        data[1] = kind;
        data[2] = 1; // COption::Some
        data[3..35].copy_from_slice(self.a[POOL].address().as_ref());
        let metas = [
            InstructionAccount::writable(acc.address()),
            InstructionAccount::readonly_signer(user.address()),
        ];
        self.call(self.a[tp].address(), &metas, &[acc, user], &data, false)
    }

    /// System `TransferWithSeed { lamports: extra, from_seed: tail,
    /// from_owner: System }`: `extras[0]` is `create_with_seed(user, tail,
    /// System)`, and the only signature needed is the base's.
    fn transfer_with_seed(&self, d: &Data<'_>) -> ProgramResult {
        let from = self.extra(0)?;
        let user = &self.a[USER];
        let to = &self.a[VAULT_IN];
        let seed = d.tail;
        if seed.len() > MAX_SEED_LEN {
            return Err(err(ERR_BAD_DATA));
        }
        // [11 u32][lamports u64][len u64][seed][owner 32]
        let mut data = [0u8; 4 + 8 + 8 + MAX_SEED_LEN + 32];
        data[0] = SYS_TRANSFER_WITH_SEED;
        data[4..12].copy_from_slice(&d.extra.to_le_bytes());
        data[12..20].copy_from_slice(&(seed.len() as u64).to_le_bytes());
        data[20..20 + seed.len()].copy_from_slice(seed);
        // The System owner is all zero: the 32 bytes after the seed already are.
        let len = 20 + seed.len() + 32;
        let metas = [
            InstructionAccount::writable(from.address()),
            InstructionAccount::readonly_signer(user.address()),
            InstructionAccount::writable(to.address()),
        ];
        self.call(&SYSTEM, &metas, &[from, user, to], &data[..len], false)
    }

    /// System `AssignWithSeed { base: user, seed: tail, owner }` or, with
    /// `space`, `AllocateWithSeed { base: user, seed: tail, space, owner }`,
    /// on `extras[0]`: the only signature needed is the base's, and the
    /// System program wants `extras[0] == create_with_seed(user, tail,
    /// owner)`.
    fn with_seed(
        &self,
        d: &Data<'_>,
        disc: u8,
        space: Option<u64>,
        owner: &Address,
    ) -> ProgramResult {
        let target = self.extra(0)?;
        let user = &self.a[USER];
        let seed = d.tail;
        if seed.len() > MAX_SEED_LEN {
            return Err(err(ERR_BAD_DATA));
        }
        // [disc u32][base 32][len u64][seed]([space u64])[owner 32]
        let mut data = [0u8; 4 + 32 + 8 + MAX_SEED_LEN + 8 + 32];
        data[0] = disc;
        data[4..36].copy_from_slice(user.address().as_ref());
        data[36..44].copy_from_slice(&(seed.len() as u64).to_le_bytes());
        let mut at = 44 + seed.len();
        data[44..at].copy_from_slice(seed);
        if let Some(space) = space {
            data[at..at + 8].copy_from_slice(&space.to_le_bytes());
            at += 8;
        }
        data[at..at + 32].copy_from_slice(owner.as_ref());
        let metas = [
            InstructionAccount::writable(target.address()),
            InstructionAccount::readonly_signer(user.address()),
        ];
        self.call(&SYSTEM, &metas, &[target, user], &data[..at + 32], false)
    }

    /// `SyncNative(user_dst)` on the output token program: no signature,
    /// anyone may ask for it.
    fn sync_native(&self) -> ProgramResult {
        let dst = &self.a[USER_DST];
        let metas = [InstructionAccount::writable(dst.address())];
        self.call(
            self.a[TP_OUT].address(),
            &metas,
            &[dst],
            &[TOKEN_SYNC_NATIVE],
            false,
        )
    }

    /// System `CreateAccount` of `extras[0]`, the stub's PDA
    /// `[b"nascent", user]` (signed with its seeds), paid by the user: an
    /// account born inside the CPI that ends up not owned by System.
    fn create_nascent(&self, d: &Data<'_>) -> ProgramResult {
        let new = self.extra(0)?;
        let user = &self.a[USER];
        if d.tail.len() < 8 {
            return Err(err(ERR_BAD_DATA));
        }
        let space = u64_at(d.tail, 0);
        let (key, bump) = find_pda(&[NASCENT_SEED, user.address().as_ref()], self.program_id)?;
        if &key != new.address() {
            return Err(err(ERR_BAD_ACCOUNTS));
        }
        let mut data = [0u8; 52];
        data[0] = SYS_CREATE_ACCOUNT;
        data[4..12].copy_from_slice(&d.extra.to_le_bytes());
        data[12..20].copy_from_slice(&space.to_le_bytes());
        data[20..52].copy_from_slice(self.program_id.as_ref());
        let metas = [
            InstructionAccount::writable_signer(user.address()),
            InstructionAccount::writable_signer(new.address()),
        ];
        let ix = InstructionView {
            program_id: &SYSTEM,
            data: &data,
            accounts: &metas,
        };
        let b = [bump];
        let seeds = [
            Seed::from(NASCENT_SEED),
            Seed::from(user.address().as_ref()),
            Seed::from(&b),
        ];
        let signer = Signer::from(&seeds);
        invoke_signed(&ix, &[user, new], core::slice::from_ref(&signer))
    }

    /// `REENTER`'s CPI: program `extras[0]`, accounts `extras[1..]` with
    /// the privileges they arrived with, data the tail.
    ///
    /// Up to 63 accounts do not fit the 4 KiB SBF frame (72 B each between
    /// `InstructionAccount` and `CpiAccount`): the two vectors live in the
    /// heap region. The runtime gives it to every invocation (32 KiB from
    /// `HEAP_START_ADDRESS`, without `RequestHeapFrame`), and with
    /// `no_allocator!()` no allocator claims it: it is all the stub's.
    #[inline(never)]
    fn reenter(&self, data: &[u8]) -> ProgramResult {
        let program = self.extra(0)?;
        let rest = &self.extras[1..];
        let n = rest.len();
        if n > MAX_REENTER_ACCOUNTS {
            return Err(err(ERR_BAD_ACCOUNTS));
        }
        let (ix_accounts, cpi_accounts) = heap_arrays();
        for (i, acc) in rest.iter().enumerate() {
            ix_accounts[i].write(InstructionAccount::from(acc));
            CpiAccount::init_from_account_view(acc, &mut cpi_accounts[i]);
        }
        // SAFETY: the first `n` elements were written above.
        let (metas, infos) = unsafe {
            (
                core::slice::from_raw_parts(ix_accounts.as_ptr() as *const InstructionAccount, n),
                core::slice::from_raw_parts(cpi_accounts.as_ptr() as *const CpiAccount, n),
            )
        };
        let ix = InstructionView {
            program_id: program.address(),
            data,
            accounts: metas,
        };
        // SAFETY: no borrow of these accounts' data is alive.
        unsafe { invoke_signed_unchecked(&ix, infos, &[]) };
        Ok(())
    }
}

/// The mint's decimals (`data[44]`), for `TransferChecked`.
fn decimals(mint: &AccountView) -> Result<u8, ProgramError> {
    if mint.data_len() < 45 {
        return Err(err(ERR_BAD_ACCOUNTS));
    }
    // SAFETY: a read of one byte within `data_len`, no mutable borrow alive.
    Ok(unsafe { mint.borrow_unchecked() }[44])
}

type HeapArrays<'a> = (
    &'a mut [MaybeUninit<InstructionAccount<'a>>],
    &'a mut [MaybeUninit<CpiAccount<'a>>],
);

/// The two vectors of `REENTER`'s CPI in the heap region (SBF), on the
/// stack on the host, where the stub compiles and does not run.
#[cfg(target_os = "solana")]
fn heap_arrays<'a>() -> HeapArrays<'a> {
    let base = pinocchio::entrypoint::HEAP_START_ADDRESS as usize;
    let cpi_off = MAX_REENTER_ACCOUNTS * core::mem::size_of::<InstructionAccount>();
    // SAFETY: with `no_allocator!()` the heap region (32 KiB) is all ours,
    // and 64 · (16 + 56) B fit in it. One call per instruction.
    unsafe {
        (
            core::slice::from_raw_parts_mut(
                base as *mut MaybeUninit<InstructionAccount>,
                MAX_REENTER_ACCOUNTS,
            ),
            core::slice::from_raw_parts_mut(
                (base + cpi_off) as *mut MaybeUninit<CpiAccount>,
                MAX_REENTER_ACCOUNTS,
            ),
        )
    }
}

#[cfg(not(target_os = "solana"))]
fn heap_arrays<'a>() -> HeapArrays<'a> {
    // On the host the stub does not run: empty vectors, and the CPI does not start.
    (&mut [], &mut [])
}

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
