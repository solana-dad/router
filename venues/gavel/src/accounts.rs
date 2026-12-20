//! **The pool account**, decoded from its bytes: what a swap reads of it.
//!
//! A pool is one account of [`PoolState::LEN`] bytes, a `PoolHeader` and
//! an `Amm` laid out as C structs (`program/src/program/accounts.rs`,
//! `crates/plasma_state/src/amm.rs`):
//!
//! | At | Field |
//! |---|---|
//! | 0 | the discriminator |
//! | 8 | the sequence number |
//! | 16 | the base token: decimals (u32), the vault's bump (u32), the mint, the vault |
//! | 88 | the quote token, the same |
//! | 160 | three protocol fee recipients of 56 bytes: the wallet, its shares, its fees accumulated and collected |
//! | 424 | the swap sequence number |
//! | 528 | the fee in basis points (u32), the protocol's share of it in percent (u32), the LP vesting window |
//! | 544 | the LP reward factor (I80F48) |
//! | 560 | the LP shares, the snapshot's slot, the snapshot's base and quote, the base and quote reserves, the LP and the protocol fees accumulated (u64 each) |
//!
//! Every offset is a constant, read with `get`: no bytes make the decoder
//! panic.

use dad_venue::Address;

/// The first eight bytes of a pool's account
/// (`POOL_ACCOUNT_DISCRIMINATOR`).
pub const DISCRIMINATOR: [u8; 8] = [116, 210, 187, 119, 196, 196, 52, 137];

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        d.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// One token of a pool: its mint, its vault and the bump the vault was
/// made with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub decimals: u32,
    pub vault_bump: u32,
    pub mint: Address,
    pub vault: Address,
}

impl Token {
    const DECIMALS_AT: usize = 0;
    const BUMP_AT: usize = 4;
    const MINT_AT: usize = 8;
    const VAULT_AT: usize = 40;

    fn decode(d: &[u8], at: usize) -> Option<Token> {
        Some(Token {
            decimals: u32_at(d, at + Self::DECIMALS_AT)?,
            vault_bump: u32_at(d, at + Self::BUMP_AT)?,
            mint: key_at(d, at + Self::MINT_AT)?,
            vault: key_at(d, at + Self::VAULT_AT)?,
        })
    }
}

/// A pool's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub base: Token,
    pub quote: Token,
    /// The shares of the three protocol fee recipients: a swap divides the
    /// protocol's fees by their sum, and fails where it is nothing.
    pub fee_shares: [u64; 3],
    /// The fee, in basis points of the quote token a swap moves.
    pub fee_bps: u32,
    /// The protocol's part of the fee, in percent; the LPs have the rest.
    pub protocol_pct: u32,
    pub total_lp_shares: u64,
    /// The first slot of the leader window the snapshot was taken in.
    pub slot_snapshot: u64,
    pub base_snapshot: u64,
    pub quote_snapshot: u64,
    /// The reserves: what the pool prices on. The vaults hold them and the
    /// fees not yet withdrawn.
    pub base_reserves: u64,
    pub quote_reserves: u64,
    /// The fees accumulated, in the quote token.
    pub lp_fees: u64,
    pub protocol_fees: u64,
}

impl PoolState {
    pub const BASE_AT: usize = 16;
    pub const BASE_MINT_AT: usize = Self::BASE_AT + Token::MINT_AT;
    pub const QUOTE_AT: usize = 88;
    pub const QUOTE_MINT_AT: usize = Self::QUOTE_AT + Token::MINT_AT;
    pub const FEE_RECIPIENTS_AT: usize = 160;
    /// The length of a fee recipient, and where its shares sit in it.
    pub const FEE_RECIPIENT_LEN: usize = 56;
    pub const SHARES_IN_RECIPIENT: usize = 32;
    pub const AMM_AT: usize = 528;
    pub const FEE_BPS_AT: usize = Self::AMM_AT;
    pub const PROTOCOL_PCT_AT: usize = Self::AMM_AT + 4;
    pub const TOTAL_LP_SHARES_AT: usize = Self::AMM_AT + 32;
    pub const SLOT_SNAPSHOT_AT: usize = Self::AMM_AT + 40;
    pub const BASE_SNAPSHOT_AT: usize = Self::AMM_AT + 48;
    pub const QUOTE_SNAPSHOT_AT: usize = Self::AMM_AT + 56;
    pub const BASE_RESERVES_AT: usize = Self::AMM_AT + 64;
    pub const QUOTE_RESERVES_AT: usize = Self::AMM_AT + 72;
    pub const LP_FEES_AT: usize = Self::AMM_AT + 80;
    pub const PROTOCOL_FEES_AT: usize = Self::AMM_AT + 88;
    /// The length of every pool's account.
    pub const LEN: usize = 624;

    /// The pool in `data`, or `None` for bytes that are not a pool's: of
    /// another length or another discriminator.
    pub fn decode(data: &[u8]) -> Option<PoolState> {
        if data.len() != Self::LEN || data.get(..8)? != DISCRIMINATOR {
            return None;
        }
        let shares = |i: usize| {
            u64_at(
                data,
                Self::FEE_RECIPIENTS_AT + i * Self::FEE_RECIPIENT_LEN + Self::SHARES_IN_RECIPIENT,
            )
        };
        Some(PoolState {
            base: Token::decode(data, Self::BASE_AT)?,
            quote: Token::decode(data, Self::QUOTE_AT)?,
            fee_shares: [shares(0)?, shares(1)?, shares(2)?],
            fee_bps: u32_at(data, Self::FEE_BPS_AT)?,
            protocol_pct: u32_at(data, Self::PROTOCOL_PCT_AT)?,
            total_lp_shares: u64_at(data, Self::TOTAL_LP_SHARES_AT)?,
            slot_snapshot: u64_at(data, Self::SLOT_SNAPSHOT_AT)?,
            base_snapshot: u64_at(data, Self::BASE_SNAPSHOT_AT)?,
            quote_snapshot: u64_at(data, Self::QUOTE_SNAPSHOT_AT)?,
            base_reserves: u64_at(data, Self::BASE_RESERVES_AT)?,
            quote_reserves: u64_at(data, Self::QUOTE_RESERVES_AT)?,
            lp_fees: u64_at(data, Self::LP_FEES_AT)?,
            protocol_fees: u64_at(data, Self::PROTOCOL_FEES_AT)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No length and no byte makes the decoder panic, and only a pool's
    /// length with its discriminator decodes.
    #[test]
    fn any_bytes_decode_or_are_refused_without_a_panic() {
        let mut pool = vec![0u8; PoolState::LEN];
        pool[..8].copy_from_slice(&DISCRIMINATOR);
        assert!(PoolState::decode(&pool).is_some());
        for len in 0..PoolState::LEN + 9 {
            let bytes: Vec<u8> = (0..len).map(|i| i as u8).collect();
            assert_eq!(PoolState::decode(&bytes), None, "{len}");
        }
        for at in 0..8 {
            let mut other = pool.clone();
            other[at] ^= 1;
            assert_eq!(PoolState::decode(&other), None, "{at}");
        }
    }

    /// Each field is read where the program's structs put it: a byte
    /// pattern written at each offset comes back in its field.
    #[test]
    fn each_field_is_read_at_its_offset() {
        let mut d = vec![0u8; PoolState::LEN];
        d[..8].copy_from_slice(&DISCRIMINATOR);
        let put =
            |d: &mut Vec<u8>, at: usize, v: u64| d[at..at + 8].copy_from_slice(&v.to_le_bytes());
        d[PoolState::BASE_AT..][..4].copy_from_slice(&6u32.to_le_bytes());
        d[PoolState::BASE_AT + 4..][..4].copy_from_slice(&254u32.to_le_bytes());
        d[PoolState::BASE_MINT_AT..][..32].copy_from_slice(&[1; 32]);
        d[PoolState::BASE_AT + 40..][..32].copy_from_slice(&[2; 32]);
        d[PoolState::QUOTE_MINT_AT..][..32].copy_from_slice(&[3; 32]);
        d[PoolState::QUOTE_AT + 40..][..32].copy_from_slice(&[4; 32]);
        put(&mut d, PoolState::FEE_RECIPIENTS_AT + 32, 100);
        put(&mut d, PoolState::FEE_RECIPIENTS_AT + 56 + 32, 7);
        put(&mut d, PoolState::FEE_RECIPIENTS_AT + 112 + 32, 9);
        d[PoolState::FEE_BPS_AT..][..4].copy_from_slice(&30u32.to_le_bytes());
        d[PoolState::PROTOCOL_PCT_AT..][..4].copy_from_slice(&100u32.to_le_bytes());
        for (i, at) in [
            PoolState::TOTAL_LP_SHARES_AT,
            PoolState::SLOT_SNAPSHOT_AT,
            PoolState::BASE_SNAPSHOT_AT,
            PoolState::QUOTE_SNAPSHOT_AT,
            PoolState::BASE_RESERVES_AT,
            PoolState::QUOTE_RESERVES_AT,
            PoolState::LP_FEES_AT,
            PoolState::PROTOCOL_FEES_AT,
        ]
        .into_iter()
        .enumerate()
        {
            put(&mut d, at, 1000 + i as u64);
        }
        let s = PoolState::decode(&d).unwrap();
        assert_eq!((s.base.decimals, s.base.vault_bump), (6, 254));
        assert_eq!(s.base.mint, Address::new_from_array([1; 32]));
        assert_eq!(s.base.vault, Address::new_from_array([2; 32]));
        assert_eq!(s.quote.mint, Address::new_from_array([3; 32]));
        assert_eq!(s.quote.vault, Address::new_from_array([4; 32]));
        assert_eq!(s.fee_shares, [100, 7, 9]);
        assert_eq!((s.fee_bps, s.protocol_pct), (30, 100));
        assert_eq!(
            [
                s.total_lp_shares,
                s.slot_snapshot,
                s.base_snapshot,
                s.quote_snapshot,
                s.base_reserves,
                s.quote_reserves,
                s.lp_fees,
                s.protocol_fees
            ],
            [1000, 1001, 1002, 1003, 1004, 1005, 1006, 1007]
        );
    }
}
