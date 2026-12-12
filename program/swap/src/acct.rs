//! Read serialized runtime accounts without copying. Read balances again after a CPI.

use core::ptr::read_unaligned;

use dad_wire::consts::{
    ACCOUNT_TYPE_ACCOUNT, ACCOUNT_TYPE_OFF, MULTISIG_LEN, TA_AMOUNT, TA_MINT, TA_OWNER, TA_STATE,
    TOKEN_2022_PROGRAM, TOKEN_ACCOUNT_LEN, TOKEN_PROGRAM,
};
use pinocchio::{AccountView, Address};

/// Token account owner: neither token program, Token, or Token-2022.
pub const TP_NONE: u8 = 0;
pub const TP_TOKEN: u8 = 1;
pub const TP_T22: u8 = 2;

/// Compare keys using four unaligned u64 reads per key.
#[inline(always)]
pub fn key_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let (a, b) = (a.as_ptr() as *const u64, b.as_ptr() as *const u64);
    // SAFETY: Both inputs contain 32 valid bytes. The reads are unaligned.
    unsafe {
        read_unaligned(a) == read_unaligned(b)
            && read_unaligned(a.add(1)) == read_unaligned(b.add(1))
            && read_unaligned(a.add(2)) == read_unaligned(b.add(2))
            && read_unaligned(a.add(3)) == read_unaligned(b.add(3))
    }
}

/// The zero address denotes System or an empty row.
#[inline(always)]
pub fn is_zero_key(a: &[u8; 32]) -> bool {
    let a = a.as_ptr() as *const u64;
    // SAFETY: The input contains 32 valid bytes. The reads are unaligned.
    unsafe {
        (read_unaligned(a)
            | read_unaligned(a.add(1))
            | read_unaligned(a.add(2))
            | read_unaligned(a.add(3)))
            == 0
    }
}

/// View a 32-byte key as an address.
#[inline(always)]
pub fn as_address(k: &[u8; 32]) -> &Address {
    // SAFETY: Address is transparent over [u8; 32].
    unsafe { &*(k as *const [u8; 32] as *const Address) }
}

#[inline(always)]
pub fn key(a: &AccountView) -> &[u8; 32] {
    a.address().as_array()
}

#[inline(always)]
pub fn owner(a: &AccountView) -> &[u8; 32] {
    a.owner().as_array()
}

/// Read account data only between CPIs; never retain a slice across one.
#[inline(always)]
pub fn data(a: &AccountView) -> &[u8] {
    // SAFETY: No mutable borrow of account data is live.
    unsafe { a.borrow_unchecked() }
}

#[inline(always)]
pub fn token_prog(owner: &[u8; 32]) -> u8 {
    if key_eq(owner, &TOKEN_PROGRAM) {
        TP_TOKEN
    } else if key_eq(owner, &TOKEN_2022_PROGRAM) {
        TP_T22
    } else {
        TP_NONE
    }
}

#[inline(always)]
pub fn tp_key(tp: u8) -> &'static [u8; 32] {
    if tp == TP_T22 {
        &TOKEN_2022_PROGRAM
    } else {
        &TOKEN_PROGRAM
    }
}

/// Check the token account shape, not its state. In particular, reject an extended
/// mint, and a multisig: its 355 bytes hold signers anyone chooses, and can
/// read as a token account of any owner with the account type at 165.
/// Token-2022 pads an extended account so that it is never 355 bytes long.
#[inline(always)]
pub fn token_shape(d: &[u8]) -> bool {
    d.len() == TOKEN_ACCOUNT_LEN
        || (d.len() > TOKEN_ACCOUNT_LEN
            && d.len() != MULTISIG_LEN
            && d[ACCOUNT_TYPE_OFF] == ACCOUNT_TYPE_ACCOUNT)
}

#[inline(always)]
pub fn token_state(d: &[u8]) -> u8 {
    d.get(TA_STATE).copied().unwrap_or(0)
}

#[inline(always)]
pub fn key_at(d: &[u8], off: usize) -> Option<&[u8; 32]> {
    d.get(off..off.checked_add(32)?)?.try_into().ok()
}

#[inline(always)]
pub fn token_mint(d: &[u8]) -> Option<&[u8; 32]> {
    key_at(d, TA_MINT)
}

#[inline(always)]
pub fn token_owner(d: &[u8]) -> Option<&[u8; 32]> {
    key_at(d, TA_OWNER)
}

/// Read the amount of a token account; a closed or shortened account may not have one.
#[inline(always)]
pub fn token_amount(d: &[u8]) -> Option<u64> {
    let b: [u8; 8] = d.get(TA_AMOUNT..TA_AMOUNT + 8)?.try_into().ok()?;
    Some(u64::from_le_bytes(b))
}

/// The native tag is a u32 at 109, followed by the rent reserve at 113.
pub const TA_IS_NATIVE: usize = 109;
pub const TA_NATIVE_RESERVE: usize = 113;

pub const TA_NATIVE_END: usize = 121;

/// Measure the same balance before and after CPI. For wrapped SOL, count lamports
/// above the native reserve, not the recorded token amount: SyncNative changes the
/// amount without adding value. A closed or short account has no balance.
#[inline(always)]
pub fn token_balance(d: &[u8], lamports: u64) -> u64 {
    if d.len() < TA_NATIVE_END {
        return 0;
    }
    let p = d.as_ptr();
    // SAFETY: The length check above covers all three unaligned reads.

    unsafe {
        if read_unaligned(p.add(TA_IS_NATIVE) as *const u32) != 0 {
            let reserve = u64::from_le(read_unaligned(p.add(TA_NATIVE_RESERVE) as *const u64));
            lamports.saturating_sub(reserve)
        } else {
            u64::from_le(read_unaligned(p.add(TA_AMOUNT) as *const u64))
        }
    }
}

/// Match the config to the address derived for this deploy and the stored bump. The
/// caller checks ownership.
#[inline(always)]
pub fn is_config_of(c: &AccountView, bump: u8, program_id: &[u8; 32]) -> bool {
    let mut want = [0u8; 32];
    crate::sys::config_address(bump, program_id, &mut want);
    key_eq(&want, key(c))
}

/// An extended mint can have the same owner and sufficient length. Require the account
/// type as well.
#[inline(always)]
pub fn leg_token_prog(a: &AccountView) -> u8 {
    if !token_shape(data(a)) {
        return TP_NONE;
    }
    token_prog(owner(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_compare_as_four_words() {
        let a = [7u8; 32];
        let mut b = a;
        assert!(key_eq(&a, &b));
        for i in 0..32 {
            b[i] ^= 1;
            assert!(!key_eq(&a, &b), "byte {i}");
            b[i] ^= 1;
        }
        assert!(is_zero_key(&[0; 32]));
        let mut z = [0u8; 32];
        z[31] = 1;
        assert!(!is_zero_key(&z));
        assert!(key_eq(&z[..].try_into().unwrap(), &z));
        assert_eq!(token_prog(&TOKEN_PROGRAM), TP_TOKEN);
        assert_eq!(token_prog(&TOKEN_2022_PROGRAM), TP_T22);
        assert_eq!(token_prog(&[0; 32]), TP_NONE);
    }

    #[test]
    fn the_token_shape_is_165_or_an_account_type_2() {
        let mut d = [0u8; 200];
        assert!(token_shape(&d[..165]));
        assert!(!token_shape(&d[..164]));
        assert!(!token_shape(&d[..170]));
        d[165] = 2;
        assert!(token_shape(&d[..170]));
        d[165] = 1;
        assert!(
            !token_shape(&d[..170]),
            "a Token-2022 mint is not a token account"
        );
        let mut msig = [0u8; MULTISIG_LEN];
        msig[165] = 2;
        assert!(!token_shape(&msig), "a multisig is not a token account");
        assert!(token_shape(&msig[..354]) && token_shape(&[2u8; 356][..]));
        d[64..72].copy_from_slice(&42u64.to_le_bytes());
        assert_eq!(token_amount(&d), Some(42));
        assert_eq!(token_amount(&d[..71]), None);
        d[108] = 2;
        assert_eq!(token_state(&d), 2);
        assert_eq!(token_state(&d[..100]), 0);
    }

    const RENT: u64 = 2_039_280;

    fn ta(amount: u64, reserve: Option<u64>) -> [u8; 165] {
        let mut d = [0u8; 165];
        d[TA_AMOUNT..TA_AMOUNT + 8].copy_from_slice(&amount.to_le_bytes());
        d[108] = 1;
        if let Some(r) = reserve {
            d[TA_IS_NATIVE] = 1;
            d[TA_NATIVE_RESERVE..TA_NATIVE_END].copy_from_slice(&r.to_le_bytes());
        }
        d
    }

    #[test]
    fn the_balance_of_a_plain_account_is_its_amount() {
        let d = ta(42, None);
        assert_eq!(token_balance(&d, RENT), 42);
        assert_eq!(token_balance(&d, RENT + 5_000_000_000), 42);
        assert_eq!(token_balance(&d, 0), 42);

        let mut long = [0u8; 200];
        long[..165].copy_from_slice(&d);
        assert_eq!(token_balance(&long, RENT), 42);
    }

    #[test]
    fn the_balance_of_a_native_account_is_its_lamports_over_the_reserve() {
        const U: u64 = 100_000;

        let synced = ta(1_000_000, Some(RENT));
        assert_eq!(token_balance(&synced, RENT + 1_000_000), 1_000_000);

        let before = ta(0, Some(RENT));
        assert_eq!(token_balance(&before, RENT + U), U);

        let after = ta(U, Some(RENT));
        assert_eq!(
            token_balance(&after, RENT + U),
            token_balance(&before, RENT + U)
        );
        assert_eq!(
            token_amount(&after).unwrap() - token_amount(&before).unwrap(),
            U
        );

        let out = 1_500_000;
        let paid = ta(out, Some(RENT));
        assert_eq!(
            token_balance(&paid, RENT + U + out - U) - token_balance(&before, RENT + U),
            out - U
        );

        let x = 777_777;
        let wrapped = ta(U + x, Some(RENT));
        assert_eq!(
            token_balance(&wrapped, RENT + U + x) - token_balance(&before, RENT + U),
            x
        );

        let y = 400_000;
        let spent = ta(1_000_000 - y, Some(RENT));
        assert_eq!(
            token_balance(&synced, RENT + 1_000_000) - token_balance(&spent, RENT + 1_000_000 - y),
            y
        );

        assert_eq!(token_balance(&synced, RENT - 1), 0);
        assert_eq!(token_balance(&synced, 0), 0);
    }

    #[test]
    fn a_short_account_has_no_balance_and_the_whole_tag_counts() {
        let d = ta(42, Some(RENT));
        assert_eq!(token_balance(&d[..TA_NATIVE_END - 1], RENT + 42), 0);
        assert_eq!(token_balance(&d[..TA_NATIVE_END], RENT + 42), 42);
        assert_eq!(token_balance(&[], 0), 0);
        let mut odd = ta(42, None);
        odd[TA_IS_NATIVE + 3] = 1;
        odd[TA_NATIVE_RESERVE..TA_NATIVE_END].copy_from_slice(&RENT.to_le_bytes());
        assert_eq!(token_balance(&odd, RENT + 7), 7);

        const { assert!(TA_IS_NATIVE >= 72 && TA_NATIVE_END <= 165) };
    }
}
