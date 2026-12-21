//! **The pool account**, decoded from its bytes: what a swap reads of it.
//!
//! A Saber pool (`SwapInfo`) is one account of [`PoolState::LEN`] bytes,
//! packed with no discriminator: whether it is initialized and paused, the
//! nonce of its authority, the amplification and its ramp, the admin's
//! keys, the two vaults, the pool mint, the two mints, the two accounts
//! the admin's share of the fee goes to, and the fees. The reserves are
//! the vaults' balances.

use dad_venue::Address;

/// The first byte of every pool the program reads: initialized.
pub const PREFIX: [u8; 1] = [1];

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn i64_at(d: &[u8], at: usize) -> Option<i64> {
    Some(i64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// **The amplification and its ramp**: from `initial` at `start` to
/// `target` at `stop`, linearly on the chain's clock; `target` from
/// `stop` on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Amp {
    pub initial: u64,
    pub target: u64,
    pub start: i64,
    pub stop: i64,
}

/// **The fees**: a trade's fee is `trade_numerator / trade_denominator`
/// of what the curve pays, and the admin takes `admin_numerator /
/// admin_denominator` of that fee out of the output vault. The program's
/// withdrawal fees are not a swap's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fees {
    pub admin_numerator: u64,
    pub admin_denominator: u64,
    pub trade_numerator: u64,
    pub trade_denominator: u64,
}

/// One side of a pool: its vault, its mint and the account the admin's
/// share of a fee paid in it goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub vault: Address,
    pub mint: Address,
    pub admin_fees: Address,
}

/// A pool's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    /// Whether the admin paused it: the program refuses every swap.
    pub paused: bool,
    /// The nonce of the vaults' authority ([`crate::program::authority`]).
    pub nonce: u8,
    pub amp: Amp,
    pub a: Token,
    pub b: Token,
    pub fees: Fees,
}

impl PoolState {
    pub const PAUSED_AT: usize = 1;
    pub const NONCE_AT: usize = 2;
    pub const INITIAL_AMP_AT: usize = 3;
    pub const TARGET_AMP_AT: usize = 11;
    pub const START_RAMP_AT: usize = 19;
    pub const STOP_RAMP_AT: usize = 27;
    pub const VAULT_A_AT: usize = 107;
    pub const VAULT_B_AT: usize = 139;
    pub const MINT_A_AT: usize = 203;
    pub const MINT_B_AT: usize = 235;
    pub const ADMIN_FEES_A_AT: usize = 267;
    pub const ADMIN_FEES_B_AT: usize = 299;
    pub const FEES_AT: usize = 331;
    /// The length of every pool's account.
    pub const LEN: usize = 395;

    /// The pool in `data`, or `None` for bytes the program does not read
    /// as one: of another length, not initialized, or a flag that is
    /// neither 0 nor 1.
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        if data.len() != Self::LEN || *data.first()? != PREFIX[0] {
            return None;
        }
        let paused = match *data.get(Self::PAUSED_AT)? {
            0 => false,
            1 => true,
            _ => return None,
        };
        let token = |vault: usize, mint: usize, admin_fees: usize| -> Option<Token> {
            Some(Token {
                vault: key_at(data, vault)?,
                mint: key_at(data, mint)?,
                admin_fees: key_at(data, admin_fees)?,
            })
        };
        let fee = |n: usize| u64_at(data, Self::FEES_AT + 8 * n);
        Some(PoolState {
            paused,
            nonce: *data.get(Self::NONCE_AT)?,
            amp: Amp {
                initial: u64_at(data, Self::INITIAL_AMP_AT)?,
                target: u64_at(data, Self::TARGET_AMP_AT)?,
                start: i64_at(data, Self::START_RAMP_AT)?,
                stop: i64_at(data, Self::STOP_RAMP_AT)?,
            },
            a: token(Self::VAULT_A_AT, Self::MINT_A_AT, Self::ADMIN_FEES_A_AT)?,
            b: token(Self::VAULT_B_AT, Self::MINT_B_AT, Self::ADMIN_FEES_B_AT)?,
            // The admin's trade fee, the admin's withdrawal fee, the trade
            // fee and the withdrawal fee, each a numerator then a
            // denominator.
            fees: Fees {
                admin_numerator: fee(0)?,
                admin_denominator: fee(1)?,
                trade_numerator: fee(4)?,
                trade_denominator: fee(5)?,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> Vec<u8> {
        let mut d = vec![0u8; PoolState::LEN];
        d[0] = 1;
        d
    }

    /// No length and no byte makes the decoder panic, and only an
    /// initialized pool's length with flags of 0 or 1 decodes.
    #[test]
    fn any_bytes_decode_or_are_refused_without_a_panic() {
        assert!(PoolState::decode(&pool()).is_some());
        for len in 0..PoolState::LEN + 9 {
            let bytes: Vec<u8> = (0..len).map(|i| i as u8).collect();
            assert_eq!(PoolState::decode(&bytes), None, "{len}");
        }
        for (at, byte) in [(0, 0), (0, 2), (1, 2), (1, 255)] {
            let mut other = pool();
            other[at] = byte;
            assert_eq!(PoolState::decode(&other), None, "{at}: {byte}");
        }
        let mut paused = pool();
        paused[PoolState::PAUSED_AT] = 1;
        assert!(PoolState::decode(&paused).unwrap().paused);
    }

    /// Each field is read where the program packs it.
    #[test]
    fn every_field_is_at_its_place() {
        let mut d = pool();
        d[PoolState::NONCE_AT] = 254;
        for (at, n) in [
            (PoolState::INITIAL_AMP_AT, 100u64),
            (PoolState::TARGET_AMP_AT, 200),
            (PoolState::START_RAMP_AT, 300),
            (PoolState::STOP_RAMP_AT, 400),
            (PoolState::FEES_AT, 1),
            (PoolState::FEES_AT + 8, 2),
            (PoolState::FEES_AT + 32, 4),
            (PoolState::FEES_AT + 40, 10_000),
        ] {
            d[at..at + 8].copy_from_slice(&n.to_le_bytes());
        }
        for (at, n) in [
            (PoolState::VAULT_A_AT, 1u8),
            (PoolState::VAULT_B_AT, 2),
            (PoolState::MINT_A_AT, 3),
            (PoolState::MINT_B_AT, 4),
            (PoolState::ADMIN_FEES_A_AT, 5),
            (PoolState::ADMIN_FEES_B_AT, 6),
        ] {
            d[at..at + 32].copy_from_slice(&[n; 32]);
        }
        let state = PoolState::decode(&d).unwrap();
        let key = |n: u8| Address::new_from_array([n; 32]);
        assert_eq!(state.nonce, 254);
        assert_eq!(
            state.amp,
            Amp {
                initial: 100,
                target: 200,
                start: 300,
                stop: 400
            }
        );
        assert_eq!(
            (state.a.vault, state.b.vault, state.a.mint, state.b.mint),
            (key(1), key(2), key(3), key(4))
        );
        assert_eq!((state.a.admin_fees, state.b.admin_fees), (key(5), key(6)));
        assert_eq!(
            state.fees,
            Fees {
                admin_numerator: 1,
                admin_denominator: 2,
                trade_numerator: 4,
                trade_denominator: 10_000
            }
        );
    }
}
