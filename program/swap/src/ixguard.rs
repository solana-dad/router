//! When selected, inspect post-swap instructions for writes to protected accounts
//! (SPEC §9). Read the Instructions sysvar in place.

use dad_wire::consts::{
    COV_BIT_ZERO_RATE, TOKEN_2022_PROGRAM, TOKEN_IX_CLOSE_ACCOUNT, TOKEN_PROGRAM,
};
use dad_wire::SwapError::{self, Coverage, SiblingTouchesUserAccount};

use crate::acct::{key_at, key_eq};

pub const COV_BIT_IX_GUARD: u8 = 6;
const _: () = assert!(COV_BIT_IX_GUARD < COV_BIT_ZERO_RATE);

const META_LEN: usize = 33;
const FLAG_WRITABLE: u8 = 1 << 1;

#[inline(always)]
fn u16_at(d: &[u8], off: usize) -> Option<usize> {
    let b = d.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]) as usize)
}

/// Scan only the instructions after the current instruction.
pub fn scan(
    d: &[u8],
    payer: &[u8; 32],
    self_id: &[u8; 32],
    in_u: impl Fn(&[u8; 32]) -> bool,
) -> Result<(), SwapError> {
    let bad = Coverage(COV_BIT_IX_GUARD);
    let n = u16_at(d, 0).ok_or(bad)?;
    let cur = u16_at(d, d.len().checked_sub(2).ok_or(bad)?).ok_or(bad)?;
    if cur >= n {
        return Err(bad);
    }
    for k in cur + 1..n {
        let at = u16_at(d, 2 + 2 * k).ok_or(bad)?;
        let n_acc = u16_at(d, at).ok_or(bad)?;
        let metas = at + 2;
        let pid_at = metas + META_LEN * n_acc;
        let program = key_at(d, pid_at).ok_or(bad)?;
        let dlen = u16_at(d, pid_at + 32).ok_or(bad)?;
        let data = d.get(pid_at + 34..pid_at + 34 + dlen).ok_or(bad)?;
        // Allow another swap of this deploy.
        if key_eq(program, self_id) {
            continue;
        }
        // Allow closing wrapped SOL into the payer under the specified Token instruction.
        if (key_eq(program, &TOKEN_PROGRAM) || key_eq(program, &TOKEN_2022_PROGRAM))
            && data.first() == Some(&TOKEN_IX_CLOSE_ACCOUNT)
            && n_acc >= 2
        {
            let a0 = key_at(d, metas + 1).ok_or(bad)?;
            let a1 = key_at(d, metas + META_LEN + 1).ok_or(bad)?;
            if in_u(a0) && key_eq(a1, payer) {
                continue;
            }
        }
        for j in 0..n_acc {
            let m = metas + META_LEN * j;
            let flags = *d.get(m).ok_or(bad)?;
            if flags & FLAG_WRITABLE == 0 {
                continue;
            }
            if in_u(key_at(d, m + 1).ok_or(bad)?) {
                return Err(SiblingTouchesUserAccount);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_wire::consts::PROGRAM_ID;
    use std::vec::Vec;

    /// A checked view into the serialized Instructions sysvar.
    type Ix = ([u8; 32], Vec<(u8, [u8; 32])>, Vec<u8>);

    fn sysvar(ixs: &[Ix], current: u16) -> Vec<u8> {
        let n = ixs.len();
        let mut body = Vec::new();
        let mut offsets = Vec::new();
        let head = 2 + 2 * n;
        for (program, metas, data) in ixs {
            offsets.push((head + body.len()) as u16);
            body.extend_from_slice(&(metas.len() as u16).to_le_bytes());
            for (f, k) in metas {
                body.push(*f);
                body.extend_from_slice(k);
            }
            body.extend_from_slice(program);
            body.extend_from_slice(&(data.len() as u16).to_le_bytes());
            body.extend_from_slice(data);
        }
        let mut d = Vec::new();
        d.extend_from_slice(&(n as u16).to_le_bytes());
        for o in offsets {
            d.extend_from_slice(&o.to_le_bytes());
        }
        d.extend_from_slice(&body);
        d.extend_from_slice(&current.to_le_bytes());
        d
    }

    const PAYER: [u8; 32] = [1; 32];
    const USER_ATA: [u8; 32] = [2; 32];
    const OTHER: [u8; 32] = [3; 32];
    const VENUE: [u8; 32] = [9; 32];
    const W: u8 = 2;
    const WS: u8 = 3;
    const R: u8 = 0;

    fn in_u(k: &[u8; 32]) -> bool {
        *k == PAYER || *k == USER_ATA
    }

    fn us() -> Ix {
        (
            PROGRAM_ID,
            std::vec![(WS, PAYER), (R, OTHER)],
            std::vec![1, 1],
        )
    }

    #[test]
    fn a_later_sibling_that_writes_a_user_account_is_refused() {
        let tip = (VENUE, std::vec![(WS, PAYER), (W, OTHER)], std::vec![2]);
        let d = sysvar(&[us(), tip.clone()], 0);
        assert_eq!(
            scan(&d, &PAYER, &PROGRAM_ID, in_u),
            Err(SiblingTouchesUserAccount)
        );

        let d = sysvar(&[tip.clone(), us()], 1);
        assert_eq!(scan(&d, &PAYER, &PROGRAM_ID, in_u), Ok(()));

        let ro = (VENUE, std::vec![(R, USER_ATA), (W, OTHER)], std::vec![]);
        let d = sysvar(&[us(), ro], 0);
        assert_eq!(scan(&d, &PAYER, &PROGRAM_ID, in_u), Ok(()));

        let d = sysvar(&[us()], 0);
        assert_eq!(scan(&d, &PAYER, &PROGRAM_ID, in_u), Ok(()));
    }

    #[test]
    fn the_two_exceptions() {
        let d = sysvar(&[us(), us()], 0);
        assert_eq!(scan(&d, &PAYER, &PROGRAM_ID, in_u), Ok(()));

        let close = |program: [u8; 32], to: [u8; 32], tag: u8| -> Ix {
            (
                program,
                std::vec![(W, USER_ATA), (W, to), (WS, PAYER)],
                std::vec![tag],
            )
        };
        for p in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
            let d = sysvar(&[us(), close(p, PAYER, 9)], 0);
            assert_eq!(scan(&d, &PAYER, &PROGRAM_ID, in_u), Ok(()));

            let d = sysvar(&[us(), close(p, OTHER, 9)], 0);
            assert_eq!(
                scan(&d, &PAYER, &PROGRAM_ID, in_u),
                Err(SiblingTouchesUserAccount)
            );

            let d = sysvar(&[us(), close(p, PAYER, 3)], 0);
            assert_eq!(
                scan(&d, &PAYER, &PROGRAM_ID, in_u),
                Err(SiblingTouchesUserAccount)
            );
        }

        let d = sysvar(&[us(), close(VENUE, PAYER, 9)], 0);
        assert_eq!(
            scan(&d, &PAYER, &PROGRAM_ID, in_u),
            Err(SiblingTouchesUserAccount)
        );
    }

    /// The exception for another swap belongs to this deploy, not another executable
    /// at a different address.
    #[test]
    fn the_split_exception_is_this_deploy_and_not_another() {
        const OTHER_DEPLOY: [u8; 32] = [0x42; 32];
        let theirs = (
            OTHER_DEPLOY,
            std::vec![(WS, PAYER), (R, OTHER)],
            std::vec![1, 1],
        );
        let d = sysvar(&[us(), theirs.clone()], 0);
        assert_eq!(
            scan(&d, &PAYER, &PROGRAM_ID, in_u),
            Err(SiblingTouchesUserAccount)
        );

        let d = sysvar(&[theirs.clone(), theirs.clone()], 0);
        assert_eq!(scan(&d, &PAYER, &OTHER_DEPLOY, in_u), Ok(()));
        let d = sysvar(&[theirs, us()], 0);
        assert_eq!(
            scan(&d, &PAYER, &OTHER_DEPLOY, in_u),
            Err(SiblingTouchesUserAccount)
        );
    }

    #[test]
    fn a_malformed_sysvar_does_not_establish_the_guard() {
        let tip = (VENUE, std::vec![(W, OTHER)], std::vec![2]);
        let d = sysvar(&[us(), tip], 0);
        assert_eq!(scan(&d, &PAYER, &PROGRAM_ID, in_u), Ok(()));
        let bad = Err(Coverage(6));

        let mut t = d[..d.len() - 20].to_vec();
        t.extend_from_slice(&0u16.to_le_bytes());
        assert_eq!(scan(&t, &PAYER, &PROGRAM_ID, in_u), bad);

        let mut c = d.clone();
        let l = c.len();
        c[l - 2..].copy_from_slice(&5u16.to_le_bytes());
        assert_eq!(scan(&c, &PAYER, &PROGRAM_ID, in_u), bad);
        assert_eq!(scan(&[], &PAYER, &PROGRAM_ID, in_u), bad);
        assert_eq!(scan(&[1], &PAYER, &PROGRAM_ID, in_u), bad);

        let mut o = d.clone();
        o[4..6].copy_from_slice(&0xFFFFu16.to_le_bytes());
        assert_eq!(scan(&o, &PAYER, &PROGRAM_ID, in_u), bad);
    }
}
