//! Final checks (SPEC §11): enforce each balance interval, then check the account
//! identity.

use dad_wire::consts::{TA_IDENTITY, TA_STATE_FROZEN, TA_STATE_INITIALIZED};
use dad_wire::SwapError::{self, *};
use dad_wire::SwapView;
use pinocchio::AccountView;

use crate::acct::*;
use crate::heap::{Entry, IS_NATIVE_IN_IDENT, K_PAYER, K_RECIPIENT, K_SYSTEM, K_TOKEN};
use crate::tlv;

/// Measure the balance change in i128 before testing the signed bounds.
#[inline(always)]
pub fn check_box(e: &Entry, bal1: u64) -> Result<(), SwapError> {
    let delta = bal1 as i128 - e.bal0 as i128;
    if delta < e.lo as i128 {
        return Err(if e.declared != 0 {
            ClaimBelowFloor
        } else {
            UndeclaredUserDelta
        });
    }
    if delta > e.hi as i128 {
        return Err(if e.declared != 0 {
            ClaimAboveCap
        } else {
            UndeclaredUserDelta
        });
    }
    Ok(())
}

/// Check the token account state, including the account extension shape.
#[inline(always)]
fn state_ok(d: &[u8]) -> Result<(), SwapError> {
    match token_state(d) {
        TA_STATE_INITIALIZED => Ok(()),
        TA_STATE_FROZEN => Err(UserAccountFrozen),
        _ => Err(UserAccountIdentityChanged),
    }
}

/// Check lamports separately: token amounts do not capture native reserves or account
/// rent.
#[inline(always)]
fn lamports_ok(e: &Entry, lam1: u64, bal1: u64) -> Result<(), SwapError> {
    let floor = if e.ident[IS_NATIVE_IN_IDENT..IS_NATIVE_IN_IDENT + 4] != [0; 4] {
        (bal1 as i128 - e.bal0 as i128).min(0)
    } else {
        0
    };
    if (lam1 as i128 - e.lam0 as i128) < floor {
        return Err(UserAccountIdentityChanged);
    }
    Ok(())
}

/// The token identity must match the snapshot; the account may not gain a delegate or change its authority.
#[inline(never)]
fn token_identity(acc: &AccountView, e: &Entry, payer: &[u8; 32]) -> Result<(), SwapError> {
    if token_prog(owner(acc)) != e.tp {
        return Err(UserAccountIdentityChanged);
    }
    let d = data(acc);
    if !token_shape(d) {
        return Err(UserAccountIdentityChanged);
    }
    match (token_owner(d), token_mint(d)) {
        (Some(o), Some(m)) if key_eq(o, payer) && key_eq(m, &e.mint) => {}
        _ => return Err(UserAccountIdentityChanged),
    }
    state_ok(d)?;

    if d.get(TA_IDENTITY) != Some(&e.ident[..]) {
        return Err(UserAccountIdentityChanged);
    }
    tlv::account_ext_ok(d)
}

/// A third-party recipient is checked differently from an account controlled by the payer.
#[inline(never)]
fn recipient_identity(v: &SwapView<'_>, acc: &AccountView, e: &Entry) -> Result<(), SwapError> {
    if token_prog(owner(acc)) != e.tp {
        return Err(UserAccountIdentityChanged);
    }
    let d = data(acc);
    if !token_shape(d) {
        return Err(UserAccountIdentityChanged);
    }
    let wallet = v.lit(e.owner_lit).ok_or(MalformedWire)?;
    match (token_owner(d), token_mint(d)) {
        (Some(o), Some(m)) if key_eq(o, wallet) && key_eq(m, &e.mint) => {}
        _ => return Err(UserAccountIdentityChanged),
    }
    state_ok(d)
}

#[inline(never)]
pub fn run(v: &SwapView<'_>, accounts: &[AccountView], users: &[Entry]) -> Result<(), SwapError> {
    let payer = key(&accounts[0]);
    for e in users {
        let acc = accounts.get(e.ix as usize).ok_or(AccountIndexOutOfRange)?;
        let bal1 = match e.kind {
            K_PAYER | K_SYSTEM => acc.lamports(),
            // Use the same balance definition as the prelude and the leg measurements.
            _ => token_balance(data(acc), acc.lamports()),
        };
        check_box(e, bal1)?;
        match e.kind {
            K_PAYER => {
                if !is_zero_key(owner(acc)) || acc.data_len() != 0 {
                    return Err(PayerAccountEscaped);
                }
            }
            K_SYSTEM => {
                if !is_zero_key(owner(acc)) || acc.data_len() != 0 {
                    return Err(UserAccountIdentityChanged);
                }
            }
            K_TOKEN => {
                token_identity(acc, e, payer)?;
                lamports_ok(e, acc.lamports(), bal1)?;
            }

            K_RECIPIENT => recipient_identity(v, acc, e)?,
            _ => return Err(UserAccountIdentityChanged),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(bal0: u64, lo: i64, hi: i64, declared: bool) -> Entry {
        Entry {
            bal0,
            lam0: 0,
            lo,
            hi,
            mint: [0; 32],
            ident: [0; 93],
            ix: 0,
            kind: K_TOKEN,
            declared: declared as u8,
            tp: TP_TOKEN,
            gated: 0,
            mint_ix: 0,
            owner_lit: 0,
        }
    }

    fn lam_entry(bal0: u64, lam0: u64, native: bool) -> Entry {
        let mut e = entry(bal0, i64::MIN, i64::MAX, true);
        e.lam0 = lam0;
        if native {
            e.ident[IS_NATIVE_IN_IDENT] = 1;
        }
        e
    }

    #[test]
    fn the_box_names_declared_and_default_violations_apart() {
        let d = entry(1_000, -1_000, -1_000, true);
        assert_eq!(check_box(&d, 0), Ok(()));
        assert_eq!(check_box(&d, 1), Err(ClaimAboveCap));
        let d = entry(0, 500, i64::MAX, true);
        assert_eq!(check_box(&d, 499), Err(ClaimBelowFloor));
        assert_eq!(check_box(&d, i64::MAX as u64), Ok(()));

        assert_eq!(check_box(&d, u64::MAX), Err(ClaimAboveCap));
        let u = entry(7, 0, 0, false);
        assert_eq!(check_box(&u, 6), Err(UndeclaredUserDelta));
        assert_eq!(check_box(&u, 8), Err(UndeclaredUserDelta));
        assert_eq!(check_box(&u, 7), Ok(()));

        let big = entry(u64::MAX, i64::MIN, i64::MAX, true);
        assert_eq!(check_box(&big, 0), Err(ClaimBelowFloor));
        let big = entry(0, i64::MIN, i64::MAX, true);
        assert_eq!(check_box(&big, u64::MAX), Err(ClaimAboveCap));
    }

    #[test]
    fn the_lamports_of_a_token_account_may_only_go_the_way_the_balance_goes() {
        const RENT: u64 = 2_039_280;

        let plain = lam_entry(1_000_000, RENT, false);
        assert_eq!(lamports_ok(&plain, RENT, 1_000_000), Ok(()));
        assert_eq!(lamports_ok(&plain, RENT + 7, 1_000_000), Ok(()));
        assert_eq!(
            lamports_ok(&plain, RENT, 0),
            Ok(()),
            "the amount is checked by the claim"
        );
        assert_eq!(
            lamports_ok(&plain, RENT - 1, 1_000_000),
            Err(UserAccountIdentityChanged)
        );

        assert_eq!(
            lamports_ok(&plain, 0, 0),
            Err(UserAccountIdentityChanged),
            "the token amount does not cover rent"
        );

        let native = lam_entry(1_000_000, RENT + 1_000_000, true);
        assert_eq!(lamports_ok(&native, RENT + 400_000, 400_000), Ok(()));
        assert_eq!(lamports_ok(&native, RENT, 0), Ok(()), "unwrap di tutto");

        assert_eq!(
            lamports_ok(&native, 0, 0),
            Err(UserAccountIdentityChanged),
            "close: se ne va anche la rent"
        );
        assert_eq!(
            lamports_ok(&native, RENT - 1, 0),
            Err(UserAccountIdentityChanged)
        );

        let unsynced = lam_entry(5_000_000_000, RENT + 5_000_000_000, true);
        assert_eq!(
            lamports_ok(&unsynced, RENT + 5_000_000_000, 5_000_000_000),
            Ok(())
        );
        assert_eq!(lamports_ok(&unsynced, RENT, 0), Ok(()));
        let default_box = entry(5_000_000_000, 0, 0, false);
        assert_eq!(
            check_box(&default_box, 0),
            Err(UndeclaredUserDelta),
            "the unsynced 5 SOL are protected by the claim"
        );
    }

    fn wsol(amount: u64) -> [u8; 165] {
        let mut d = [0u8; 165];
        d[64..72].copy_from_slice(&amount.to_le_bytes());
        d[108] = 1;
        d[TA_IS_NATIVE] = 1;
        d[TA_NATIVE_RESERVE..TA_NATIVE_END].copy_from_slice(&2_039_280u64.to_le_bytes());
        d
    }

    /// A venue cannot count an amount-only SyncNative as route output.
    #[test]
    fn a_sync_native_by_the_venue_is_not_a_delivery() {
        const RENT: u64 = 2_039_280;
        const U: u64 = 100_000;
        let out: u64 = 1_500_000;
        let floor = entry(0, out as i64, i64::MAX, true);

        let lam0 = RENT + U;
        let bal0 = token_balance(&wsol(0), lam0);
        assert_eq!(bal0, U);
        let at = |bal0: u64| Entry {
            bal0,
            ..entry(0, out as i64, i64::MAX, true)
        };

        let lam1 = lam0 + out - U;
        let amount1 = out;
        assert_eq!(
            check_box(&floor, amount1),
            Ok(()),
            "the claim against the recorded amount"
        );
        let bal1 = token_balance(&wsol(amount1), lam1);
        assert_eq!(bal1 - bal0, out - U);
        assert_eq!(check_box(&at(bal0), bal1), Err(ClaimBelowFloor));

        assert_eq!(token_balance(&wsol(U), lam0), bal0);

        let lam1 = lam0 + out;
        let bal1 = token_balance(&wsol(out + U), lam1);
        assert_eq!(bal1 - bal0, out);
        assert_eq!(check_box(&at(bal0), bal1), Ok(()));
        let mut e = at(bal0);
        e.lam0 = lam0;
        e.ident[IS_NATIVE_IN_IDENT] = 1;
        assert_eq!(lamports_ok(&e, lam1, bal1), Ok(()));
    }
}
