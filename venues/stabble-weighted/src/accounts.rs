//! **The pool account**, decoded from its bytes: what a swap reads of it.
//!
//! A stabble weighted-swap pool (Anchor account `Pool`) keeps its tokens'
//! balances itself, scaled to nine decimals, with each token's normalized
//! weight: the tokens sit in the token accounts of a vault many pools
//! share (the vault program's, read as stabble's stable pools read theirs,
//! [`dad_venue_stabble_stable::accounts::VaultState`]), and a swap is
//! priced on the pool's own numbers. A pool of three or four tokens trades
//! each two of them, on the balances and weights of those two alone: each
//! two is a pair of the pool.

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
    /// The pair's two tokens.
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
    /// The most tokens a pool has.
    pub const MOST: usize = 4;
    /// The account of a pool of two tokens as the program allocates it:
    /// its list, its pending owner, its supply cap and what is spare. One
    /// of more is longer by each token, and some by bytes that say nothing.
    pub const LEN: usize = 292;

    /// Where the mint of the token at `place` sits.
    pub const fn mint_at(place: usize) -> usize {
        PoolState::MINT_A_AT + PoolState::TOKEN_LEN * place
    }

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

    /// How many tokens the pool of `d` has, two to four. `None` where the
    /// bytes are not one: another discriminator, a list of another count,
    /// an account too short for it.
    fn count(d: &[u8]) -> Option<usize> {
        if d.get(..8)? != PREFIX {
            return None;
        }
        let count = usize::try_from(u32_at(d, PoolState::TOKENS_AT)?).ok()?;
        let least = PoolState::LEN + PoolState::TOKEN_LEN * count.checked_sub(2)?;
        (count <= PoolState::MOST && d.len() >= least).then_some(count)
    }

    /// How many pairs the tokens make: one of two, six of four. `None`
    /// where the bytes are no pool.
    pub fn pairs(d: &[u8]) -> Option<u16> {
        PoolState::count(d).map(|n| (n * (n - 1) / 2) as u16)
    }

    /// The pool in `d` on one of its pairs: the first token with each
    /// after it, then the second with each after it, and so on. `None`
    /// where the bytes are no pool, or it has no such pair, a flag is not
    /// one, or a factor or a weight of the pair's is zero.
    pub fn decode(d: &[u8], pair: u16) -> Option<PoolState> {
        let count = PoolState::count(d)?;
        let [a, b] = (0..count)
            .flat_map(|a| (a + 1..count).map(move |b| [a, b]))
            .nth(usize::from(pair))?;
        let state = PoolState {
            vault: key_at(d, PoolState::VAULT_AT)?,
            active: bool_at(d, PoolState::ACTIVE_AT)?,
            fee: u64_at(d, PoolState::FEE_AT)?,
            a: PoolState::token(d, PoolState::mint_at(a))?,
            b: PoolState::token(d, PoolState::mint_at(b))?,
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
        let state = PoolState::decode(&pool(), 0).unwrap();
        assert_eq!(PoolState::pairs(&pool()), Some(1));
        assert_eq!(PoolState::decode(&pool(), 1), None);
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

    /// A pool of three reads each two of its tokens as a pair, in its
    /// list's order.
    #[test]
    fn a_pool_of_three_reads_each_of_its_pairs() {
        let mut d = pool();
        d.resize(PoolState::LEN + PoolState::TOKEN_LEN + 16, 0);
        d[PoolState::TOKENS_AT] = 3;
        let (from, to) = (PoolState::MINT_A_AT, PoolState::mint_at(2));
        d.copy_within(from..from + PoolState::TOKEN_LEN, to);
        d[to..to + 32].fill(3);
        d[to + 42] = 9;
        assert_eq!(PoolState::pairs(&d), Some(3));
        for (pair, places) in [[1u8, 2], [1, 3], [2, 3]].into_iter().enumerate() {
            let state = PoolState::decode(&d, pair as u16).unwrap();
            for (token, place) in [state.a, state.b].iter().zip(places) {
                assert_eq!(token.mint, Address::new_from_array([place; 32]));
                assert_eq!(token.balance, u64::from(place) + 6);
            }
        }
        assert_eq!(PoolState::decode(&d, 3), None);
    }

    /// Another count of tokens, an account too short for them, another
    /// discriminator, a flag that is not one, or a factor or weight of
    /// zero is no pool.
    #[test]
    fn what_is_not_a_pool_is_not_opened() {
        let mut long = pool();
        long.resize(1_000, 0);
        for count in [0, 1, 5] {
            long[PoolState::TOKENS_AT] = count;
            assert_eq!(PoolState::decode(&long, 0), None, "{count}");
        }
        let mut three = pool();
        three[PoolState::TOKENS_AT] = 3;
        assert_eq!(PoolState::decode(&three, 0), None);
        assert_eq!(PoolState::decode(&pool()[..PoolState::LEN - 1], 0), None);
        let mut other = pool();
        other[0] ^= 1;
        assert_eq!(PoolState::decode(&other, 0), None);
        let mut flag = pool();
        flag[PoolState::ACTIVE_AT] = 2;
        assert_eq!(PoolState::decode(&flag, 0), None);
        let mut zero = pool();
        zero[PoolState::MINT_B_AT + 50..PoolState::MINT_B_AT + 58].fill(0);
        assert_eq!(PoolState::decode(&zero, 0), None);
    }
}
