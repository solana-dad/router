//! **The pool account**, decoded from its bytes: what a swap reads of it.
//!
//! A stabble weighted-swap pool (Anchor account `Pool`) keeps its tokens'
//! balances itself, scaled to nine decimals, with each token's normalized
//! weight: the tokens sit in the token accounts of a vault many pools
//! share (the vault program's, read as stabble's stable pools read theirs,
//! [`dad_venue_stabble_stable::accounts::VaultState`]), and a swap is
//! priced on the pool's own numbers. The module prices pools of two
//! tokens; a pool of three or four is not opened.

use dad_venue::Address;

/// The pool account's Anchor discriminator: `Pool`, as the stable
/// program's.
pub const PREFIX: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];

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

fn bool_at(d: &[u8], at: usize) -> Option<bool> {
    match d.get(at)? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// **One token of a pool**: its mint, how its amounts are scaled to the
/// pool's nine decimals (multiplied by `factor` where `up`, divided where
/// not), what the pool has of it, scaled, and its normalized weight, in
/// billionths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub mint: Address,
    pub decimals: u8,
    pub up: bool,
    pub factor: u64,
    pub balance: u64,
    pub weight: u64,
}

/// A pool's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    /// The vault whose token accounts hold the pool's tokens.
    pub vault: Address,
    /// Whether the pool trades: its owner can pause it.
    pub active: bool,
    /// The swap fee, in billionths of what the curve pays.
    pub fee: u64,
    pub a: Token,
    pub b: Token,
}

impl PoolState {
    pub const VAULT_AT: usize = 40;
    pub const ACTIVE_AT: usize = 105;
    pub const FEE_AT: usize = 114;
    pub const TOKENS_AT: usize = 122;
    /// A token's place in the list: its mint, decimals, whether it scales
    /// up, the factor, the balance, the weight.
    pub const TOKEN_LEN: usize = 58;
    pub const MINT_A_AT: usize = PoolState::TOKENS_AT + 4;
    pub const MINT_B_AT: usize = PoolState::MINT_A_AT + PoolState::TOKEN_LEN;
    /// The account of a pool of two tokens as the program allocates it:
    /// its list, its pending owner, its supply cap and what is spare.
    pub const LEN: usize = 292;

    fn token(d: &[u8], at: usize) -> Option<Token> {
        Some(Token {
            mint: key_at(d, at)?,
            decimals: *d.get(at.checked_add(32)?)?,
            up: bool_at(d, at.checked_add(33)?)?,
            factor: u64_at(d, at.checked_add(34)?)?,
            balance: u64_at(d, at.checked_add(42)?)?,
            weight: u64_at(d, at.checked_add(50)?)?,
        })
    }

    /// The pool of two tokens in `d`, or `None` where the bytes are not
    /// one: another discriminator or length, a list of another count, a
    /// flag that is not one, a factor or a weight of zero.
    pub fn decode(d: &[u8]) -> Option<PoolState> {
        if d.len() != PoolState::LEN || d.get(..8)? != PREFIX {
            return None;
        }
        if u32_at(d, PoolState::TOKENS_AT)? != 2 {
            return None;
        }
        let state = PoolState {
            vault: key_at(d, PoolState::VAULT_AT)?,
            active: bool_at(d, PoolState::ACTIVE_AT)?,
            fee: u64_at(d, PoolState::FEE_AT)?,
            a: PoolState::token(d, PoolState::MINT_A_AT)?,
            b: PoolState::token(d, PoolState::MINT_B_AT)?,
        };
        let sound = |t: &Token| t.factor != 0 && t.weight != 0;
        (sound(&state.a) && sound(&state.b)).then_some(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> Vec<u8> {
        let mut d = vec![0u8; PoolState::LEN];
        d[..8].copy_from_slice(&PREFIX);
        d[PoolState::VAULT_AT..PoolState::VAULT_AT + 32].copy_from_slice(&[9; 32]);
        d[PoolState::ACTIVE_AT] = 1;
        d[PoolState::FEE_AT..PoolState::FEE_AT + 8].copy_from_slice(&20_000_000u64.to_le_bytes());
        d[PoolState::TOKENS_AT..PoolState::TOKENS_AT + 4].copy_from_slice(&2u32.to_le_bytes());
        for (at, mint, balance, weight) in [
            (PoolState::MINT_A_AT, 1u8, 7u64, 800_000_000u64),
            (PoolState::MINT_B_AT, 2, 8, 200_000_000),
        ] {
            d[at..at + 32].copy_from_slice(&[mint; 32]);
            d[at + 32] = 6;
            d[at + 33] = 1;
            d[at + 34..at + 42].copy_from_slice(&1_000u64.to_le_bytes());
            d[at + 42..at + 50].copy_from_slice(&balance.to_le_bytes());
            d[at + 50..at + 58].copy_from_slice(&weight.to_le_bytes());
        }
        d
    }

    /// The fields sit where the IDL's Borsh layout puts them.
    #[test]
    fn a_pool_of_two_reads_its_fields() {
        let state = PoolState::decode(&pool()).unwrap();
        assert_eq!(state.vault, Address::new_from_array([9; 32]));
        assert!(state.active);
        assert_eq!(state.fee, 20_000_000);
        assert_eq!(state.a.mint, Address::new_from_array([1; 32]));
        assert_eq!(
            (state.a.factor, state.a.balance, state.a.weight),
            (1_000, 7, 800_000_000)
        );
        assert_eq!(
            (
                state.b.decimals,
                state.b.up,
                state.b.balance,
                state.b.weight
            ),
            (6, true, 8, 200_000_000)
        );
    }

    /// Another count of tokens, length, discriminator, flag, or a factor
    /// or weight of zero is no pool.
    #[test]
    fn what_is_not_a_pool_of_two_is_not_opened() {
        let mut three = pool();
        three[PoolState::TOKENS_AT] = 3;
        assert_eq!(PoolState::decode(&three), None);
        assert_eq!(PoolState::decode(&pool()[..PoolState::LEN - 1]), None);
        let mut other = pool();
        other[0] ^= 1;
        assert_eq!(PoolState::decode(&other), None);
        let mut flag = pool();
        flag[PoolState::ACTIVE_AT] = 2;
        assert_eq!(PoolState::decode(&flag), None);
        let mut zero = pool();
        zero[PoolState::MINT_B_AT + 50..PoolState::MINT_B_AT + 58].fill(0);
        assert_eq!(PoolState::decode(&zero), None);
    }
}
