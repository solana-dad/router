//! Read Token-2022 extension TLVs in place: type and length as u16 followed by the
//! value. Mint and account extensions have separate rules (SPEC §§7.1, 11.1).

use dad_wire::consts::{
    ACCOUNT_EXT_ALLOWED, ACCOUNT_TYPE_MINT, ACCOUNT_TYPE_OFF, EXT_DEFAULT_ACCOUNT_STATE,
    EXT_TRANSFER_HOOK, EXT_TRANSFER_HOOK_ACCOUNT, TA_STATE_FROZEN, TLV_START, TOKEN_ACCOUNT_LEN,
};
use dad_wire::SwapError::{self, AccountExtensionDenied, MintExtensionDenied};

#[derive(Debug, PartialEq, Eq)]
pub struct Malformed;

/// Walk TLVs from TLV_START. Stop at the first denied or malformed entry.
pub fn walk(d: &[u8], mut ok: impl FnMut(u16, &[u8]) -> bool) -> Result<bool, Malformed> {
    let mut pos = TLV_START;
    while pos < d.len() {
        let t = match d.get(pos..pos + 2) {
            Some(b) => u16::from_le_bytes([b[0], b[1]]),
            None => break,
        };
        if t == 0 {
            break;
        }
        let l = match d.get(pos + 2..pos + 4) {
            Some(b) => u16::from_le_bytes([b[0], b[1]]) as usize,
            None => return Err(Malformed),
        };
        let start = pos + 4;
        let value = d.get(start..start + l).ok_or(Malformed)?;
        if !ok(t, value) {
            return Ok(false);
        }
        pos = start + l;
    }
    Ok(true)
}

/// Apply the mint’s configured mask. A masked transfer hook is denied if armed; a
/// masked default account state is denied if frozen. Other masked extensions are
/// denied when present.
pub fn mint_gate(d: &[u8], denied: u64) -> Result<(), SwapError> {
    if d.len() <= TOKEN_ACCOUNT_LEN || d[ACCOUNT_TYPE_OFF] != ACCOUNT_TYPE_MINT {
        return Ok(());
    }
    let admitted = walk(d, |t, value| {
        if t >= 64 || denied & (1u64 << t) == 0 {
            return true;
        }
        match t {
            // Deny a transfer-hook payload too short to inspect.
            EXT_TRANSFER_HOOK => match value.get(32..64) {
                Some(program) => program.iter().all(|&b| b == 0),
                None => false,
            },
            EXT_DEFAULT_ACCOUNT_STATE => match value.first() {
                Some(&state) => state != TA_STATE_FROZEN,
                None => false,
            },
            _ => false,
        }
    });
    match admitted {
        Ok(true) => Ok(()),
        _ => Err(MintExtensionDenied),
    }
}

/// The account extension allowlist is distinct from the mint mask.
pub fn account_ext_ok(d: &[u8]) -> Result<(), SwapError> {
    if d.len() <= TOKEN_ACCOUNT_LEN {
        return Ok(());
    }
    let admitted = walk(d, |t, value| {
        if t == EXT_TRANSFER_HOOK_ACCOUNT {
            value.first() == Some(&0)
        } else {
            ACCOUNT_EXT_ALLOWED.contains(&t)
        }
    });
    match admitted {
        Ok(true) => Ok(()),
        _ => Err(AccountExtensionDenied),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_wire::config::CANONICAL_T22_DENIED;
    use std::vec::Vec;

    fn image(account_type: u8, exts: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut d = std::vec![0u8; 165];
        d.push(account_type);
        for (t, v) in exts {
            d.extend_from_slice(&t.to_le_bytes());
            d.extend_from_slice(&(v.len() as u16).to_le_bytes());
            d.extend_from_slice(v);
        }
        d
    }

    fn z(n: usize) -> Vec<u8> {
        std::vec![0u8; n]
    }

    fn hook(program: u8) -> Vec<u8> {
        let mut v = std::vec![9u8; 32];
        v.extend_from_slice(&[program; 32]);
        v
    }

    const MINT: u8 = 1;
    const ACCT: u8 = 2;

    #[test]
    fn the_canonical_mask_admits_the_xstocks() {
        let x = image(
            MINT,
            &[
                (18, z(64)),
                (12, std::vec![5; 32]),
                (6, std::vec![1]),
                (25, z(56)),
                (26, z(33)),
                (4, z(65)),
                (14, hook(0)),
                (19, std::vec![3; 90]),
            ],
        );
        assert_eq!(mint_gate(&x, CANONICAL_T22_DENIED), Ok(()));

        assert_eq!(
            mint_gate(&x, CANONICAL_T22_DENIED | 1 << 12),
            Err(MintExtensionDenied)
        );

        let p = image(
            MINT,
            &[
                (12, std::vec![5; 32]),
                (6, std::vec![1]),
                (1, z(108)),
                (4, z(65)),
                (16, z(129)),
                (14, hook(0)),
                (25, z(56)),
                (18, z(64)),
                (26, z(33)),
                (19, z(40)),
            ],
        );
        assert_eq!(mint_gate(&p, CANONICAL_T22_DENIED), Ok(()));
    }

    #[test]
    fn hook_and_default_state_are_read_on_the_payload() {
        let armed = image(MINT, &[(14, hook(7))]);
        assert_eq!(
            mint_gate(&armed, CANONICAL_T22_DENIED),
            Err(MintExtensionDenied)
        );
        assert_eq!(mint_gate(&armed, 1 << 9), Ok(()), "bit 14 spento");
        let frozen = image(MINT, &[(6, std::vec![2])]);
        assert_eq!(
            mint_gate(&frozen, CANONICAL_T22_DENIED),
            Err(MintExtensionDenied)
        );
        let init = image(MINT, &[(6, std::vec![1])]);
        assert_eq!(mint_gate(&init, CANONICAL_T22_DENIED), Ok(()));

        let nt = image(MINT, &[(1, z(108)), (9, z(0))]);
        assert_eq!(
            mint_gate(&nt, CANONICAL_T22_DENIED),
            Err(MintExtensionDenied)
        );

        let short = image(MINT, &[(14, z(40))]);
        assert_eq!(
            mint_gate(&short, CANONICAL_T22_DENIED),
            Err(MintExtensionDenied)
        );
        let empty_state = image(MINT, &[(6, z(0))]);
        assert_eq!(
            mint_gate(&empty_state, CANONICAL_T22_DENIED),
            Err(MintExtensionDenied)
        );

        assert_eq!(mint_gate(&short, 0), Ok(()));
    }

    #[test]
    fn a_malformed_tlv_is_denied() {
        let mut d = image(MINT, &[(1, z(108))]);

        d.extend_from_slice(&3u16.to_le_bytes());
        d.extend_from_slice(&50u16.to_le_bytes());
        d.extend_from_slice(&[0; 10]);
        assert_eq!(mint_gate(&d, 0), Err(MintExtensionDenied));

        let mut e = image(MINT, &[(1, z(108))]);
        e.extend_from_slice(&3u16.to_le_bytes());
        assert_eq!(mint_gate(&e, 0), Err(MintExtensionDenied));
        assert_eq!(walk(&e, |_, _| true), Err(Malformed));

        let mut f = image(MINT, &[(1, z(108))]);
        f.push(7);
        assert_eq!(mint_gate(&f, 0), Ok(()));

        let mut g = image(MINT, &[(1, z(108))]);
        g.extend_from_slice(&[0, 0, 0xFF, 0xFF, 1, 2, 3]);
        assert_eq!(
            mint_gate(&g, u64::MAX),
            Err(MintExtensionDenied),
            "1 negato"
        );
        assert_eq!(mint_gate(&g, CANONICAL_T22_DENIED), Ok(()));

        assert_eq!(mint_gate(&z(82), u64::MAX), Ok(()));
        assert_eq!(mint_gate(&image(ACCT, &[(9, z(0))]), u64::MAX), Ok(()));
    }

    #[test]
    fn the_account_extension_allowlist() {
        let seen: &[&[u16]] = &[
            &[],
            &[2],
            &[7],
            &[7, 2],
            &[7, 2, 15, 27],
            &[7, 13],
            &[7, 15],
            &[7, 27, 15],
            &[15],
            &[27, 15],
        ];
        for set in seen {
            let exts: Vec<(u16, Vec<u8>)> = set
                .iter()
                .map(|&t| {
                    let len = match t {
                        2 => 8,
                        15 => 1,
                        _ => 0,
                    };
                    (t, z(len))
                })
                .collect();
            assert_eq!(account_ext_ok(&image(ACCT, &exts)), Ok(()), "{set:?}");
        }
        assert_eq!(account_ext_ok(&z(165)), Ok(()));

        for t in [5u16, 8, 11, 40] {
            let d = image(ACCT, &[(7, z(0)), (t, z(4))]);
            assert_eq!(account_ext_ok(&d), Err(AccountExtensionDenied), "{t}");
        }

        let d = image(ACCT, &[(15, std::vec![1])]);
        assert_eq!(account_ext_ok(&d), Err(AccountExtensionDenied));
        let d = image(ACCT, &[(15, z(0))]);
        assert_eq!(account_ext_ok(&d), Err(AccountExtensionDenied));

        let mut d = image(ACCT, &[(7, z(0))]);
        d.extend_from_slice(&2u16.to_le_bytes());
        d.extend_from_slice(&8u16.to_le_bytes());
        d.extend_from_slice(&[0; 4]);
        assert_eq!(account_ext_ok(&d), Err(AccountExtensionDenied));
    }
}
