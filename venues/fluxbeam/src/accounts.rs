//! **The pool account**, decoded from its bytes: what a swap reads of it.
//!
//! A pool is one account of [`PoolState::LEN`] bytes, the program's
//! `SwapVersion::SwapV1`: a version byte, the flag that it was
//! initialized, the bump of its authority, the token program of its pool
//! mint, its two vaults, its pool mint, its two mints, the token account
//! the owner's fee is minted into, eight fee words, and the curve: a type
//! and 32 bytes of its parameters. The reserves are the vaults' balances.

use dad_venue::Address;

/// The version byte of the one layout the program writes (`SwapV1`).
pub const VERSION: u8 = 1;
/// The first two bytes of every pool: its version, and initialized.
pub const PREFIX: [u8; 2] = [VERSION, 1];

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// **The curve of a pool**, by the byte of its type (`CurveType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Curve {
    /// `x · y = k` on the two vaults: what this module prices.
    ConstantProduct,
    /// Any other type the program has (a constant price, a stable or an
    /// offset curve): the module opens it and prices nothing.
    Other(u8),
}

impl Curve {
    pub const fn of(byte: u8) -> Curve {
        match byte {
            0 => Curve::ConstantProduct,
            other => Curve::Other(other),
        }
    }
}

/// **A fraction of the program's fees**: `numerator` over `denominator`.
/// The program refuses a pool whose fraction is one or more, or over
/// nothing but for `0/0`, which charges nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fraction {
    pub numerator: u64,
    pub denominator: u64,
}

/// The pool's fees, in the program's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fees {
    /// Kept by the pool: its liquidity providers'.
    pub trade: Fraction,
    /// Taken from the input too, and minted in pool tokens to the
    /// pool's fee account.
    pub owner_trade: Fraction,
    /// On withdrawals; no swap reads it.
    pub owner_withdraw: Fraction,
    /// The part of the owner's fee a swap that names a host account mints
    /// to it; the module names none.
    pub host: Fraction,
}

/// A pool's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    /// The bump of the vaults' authority ([`crate::program::authority`]).
    pub bump: u8,
    /// The token program of the pool mint, and of the fee account.
    pub pool_token_program: Address,
    pub vault_a: Address,
    pub vault_b: Address,
    pub pool_mint: Address,
    pub mint_a: Address,
    pub mint_b: Address,
    /// Where the owner's fee is minted.
    pub fee_account: Address,
    pub fees: Fees,
    /// The byte of the curve's type, as written: [`Curve::of`] reads it.
    pub curve: u8,
    /// The first word of the curve's parameters: a stable curve's
    /// amplification, nothing on a constant product.
    pub curve_word: u64,
}

impl PoolState {
    pub const BUMP_AT: usize = 2;
    pub const POOL_TOKEN_PROGRAM_AT: usize = 3;
    pub const VAULT_A_AT: usize = 35;
    pub const VAULT_B_AT: usize = 67;
    pub const POOL_MINT_AT: usize = 99;
    pub const MINT_A_AT: usize = 131;
    pub const MINT_B_AT: usize = 163;
    pub const FEE_ACCOUNT_AT: usize = 195;
    pub const FEES_AT: usize = 227;
    pub const CURVE_AT: usize = 291;
    /// The length of every pool's account: the version byte and the 323
    /// bytes of `SwapV1`.
    pub const LEN: usize = 324;

    /// The pool in `data`, or `None` for bytes that are not a pool's: of
    /// another length, another version, or not initialized.
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        if data.len() != Self::LEN || data.get(..2)? != PREFIX {
            return None;
        }
        let fraction = |at: usize| -> Option<Fraction> {
            Some(Fraction {
                numerator: u64_at(data, at)?,
                denominator: u64_at(data, at.checked_add(8)?)?,
            })
        };
        Some(PoolState {
            bump: *data.get(Self::BUMP_AT)?,
            pool_token_program: key_at(data, Self::POOL_TOKEN_PROGRAM_AT)?,
            vault_a: key_at(data, Self::VAULT_A_AT)?,
            vault_b: key_at(data, Self::VAULT_B_AT)?,
            pool_mint: key_at(data, Self::POOL_MINT_AT)?,
            mint_a: key_at(data, Self::MINT_A_AT)?,
            mint_b: key_at(data, Self::MINT_B_AT)?,
            fee_account: key_at(data, Self::FEE_ACCOUNT_AT)?,
            fees: Fees {
                trade: fraction(Self::FEES_AT)?,
                owner_trade: fraction(Self::FEES_AT + 16)?,
                owner_withdraw: fraction(Self::FEES_AT + 32)?,
                host: fraction(Self::FEES_AT + 48)?,
            },
            curve: *data.get(Self::CURVE_AT)?,
            curve_word: u64_at(data, Self::CURVE_AT + 1)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No length and no byte makes the decoder panic, and only a pool's
    /// length with its version and the flag that it was initialized
    /// decodes.
    #[test]
    fn any_bytes_decode_or_are_refused_without_a_panic() {
        let mut pool = vec![0u8; PoolState::LEN];
        pool[..2].copy_from_slice(&PREFIX);
        assert!(PoolState::decode(&pool).is_some());
        for len in 0..PoolState::LEN + 9 {
            let bytes: Vec<u8> = (0..len).map(|i| i as u8).collect();
            assert_eq!(PoolState::decode(&bytes), None, "{len}");
        }
        for at in 0..2 {
            let mut other = pool.clone();
            other[at] ^= 1;
            assert_eq!(PoolState::decode(&other), None, "{at}");
        }
    }

    /// Each fee word is read where the program writes it.
    #[test]
    fn the_fees_are_read_in_the_programs_order() {
        let mut pool = vec![0u8; PoolState::LEN];
        pool[..2].copy_from_slice(&PREFIX);
        for i in 0..8u64 {
            let at = PoolState::FEES_AT + 8 * i as usize;
            pool[at..at + 8].copy_from_slice(&(i + 1).to_le_bytes());
        }
        let fees = PoolState::decode(&pool).unwrap().fees;
        assert_eq!((fees.trade.numerator, fees.trade.denominator), (1, 2));
        assert_eq!(
            (fees.owner_trade.numerator, fees.owner_trade.denominator),
            (3, 4)
        );
        assert_eq!((fees.host.numerator, fees.host.denominator), (7, 8));
    }
}
