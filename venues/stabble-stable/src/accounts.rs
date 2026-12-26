//! **The pool account and the vault account**, decoded from their bytes:
//! what a swap reads of them.
//!
//! A stabble stable-swap pool (Anchor account `Pool`) keeps its tokens'
//! balances itself, scaled to nine decimals: the tokens sit in the token
//! accounts of a vault many pools share, and a swap is priced on the
//! pool's own numbers. A pool of three to five tokens trades each two of
//! them, on the balances of all: each two is a pair of the pool.
//!
//! The vault (Anchor account `Vault`, of stabble's vault program) names
//! the address the pool program withdraws as, the bump of the address the
//! vault signs its token accounts as, whether it is active, and the
//! beneficiary whose token account a share of every fee goes to.

use dad_venue::Address;

/// The pool account's Anchor discriminator.
pub const PREFIX: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];
/// The vault account's Anchor discriminator.
pub const VAULT_PREFIX: [u8; 8] = [211, 8, 232, 43, 2, 152, 117, 119];

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        d.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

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

fn i64_at(d: &[u8], at: usize) -> Option<i64> {
    Some(i64::from_le_bytes(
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

/// **The amplification and its ramp**, in the program's units (the
/// factor times a thousand): from `initial` at `start` to `target` at
/// `stop`, by whole minutes on the chain's clock; `target` from `stop`
/// on, `initial` up to `start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Amp {
    pub initial: u64,
    pub target: u64,
    pub start: i64,
    pub stop: i64,
}

/// **One token of a pool**: its mint, and how its amounts are scaled to
/// the pool's nine decimals: multiplied by `factor` where `up`, divided
/// where not. `balance` is what the pool has of it, scaled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub mint: Address,
    pub decimals: u8,
    pub up: bool,
    pub factor: u64,
    pub balance: u64,
}

/// A pool's account, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    /// The vault whose token accounts hold the pool's tokens.
    pub vault: Address,
    /// Whether the pool trades: its owner can pause it.
    pub active: bool,
    pub amp: Amp,
    /// The swap fee, in billionths of what the curve pays.
    pub fee: u64,
    /// The pair's two tokens, and their places in the pool's list.
    pub a: Token,
    pub b: Token,
    pub places: [u8; 2],
    /// What the pool has of every token of its list, scaled, in its
    /// order; zero past the last.
    all: [u64; PoolState::MOST],
    count: u8,
}

impl PoolState {
    pub const VAULT_AT: usize = 40;
    pub const ACTIVE_AT: usize = 105;
    pub const INITIAL_AMP_AT: usize = 106;
    pub const TARGET_AMP_AT: usize = 108;
    pub const RAMP_START_AT: usize = 110;
    pub const RAMP_STOP_AT: usize = 118;
    pub const FEE_AT: usize = 126;
    pub const TOKENS_AT: usize = 134;
    /// A token's place in the list: its mint, decimals, whether it scales
    /// up, the factor, the balance.
    pub const TOKEN_LEN: usize = 50;
    pub const MINT_A_AT: usize = PoolState::TOKENS_AT + 4;
    pub const MINT_B_AT: usize = PoolState::MINT_A_AT + PoolState::TOKEN_LEN;
    /// The most tokens a pool has.
    pub const MOST: usize = 5;
    /// The account of a pool of two tokens: what the program allocates
    /// for its list, its pending owner and its supply cap. One of more is
    /// longer by each token, and some by a few bytes that say nothing.
    pub const LEN: usize = 288;
    /// The program's amplification is a factor times this.
    pub const AMP_PRECISION: u64 = 1_000;

    /// Where the mint of the token at `place` sits.
    pub const fn mint_at(place: usize) -> usize {
        PoolState::MINT_A_AT + PoolState::TOKEN_LEN * place
    }

    /// What the pool has of every token, scaled, in its order.
    pub fn balances(&self) -> &[u64] {
        &self.all[..usize::from(self.count)]
    }

    fn token(d: &[u8], at: usize) -> Option<Token> {
        Some(Token {
            mint: key_at(d, at)?,
            decimals: *d.get(at.checked_add(32)?)?,
            up: bool_at(d, at.checked_add(33)?)?,
            factor: u64_at(d, at.checked_add(34)?)?,
            balance: u64_at(d, at.checked_add(42)?)?,
        })
    }

    /// How many tokens the pool of `d` has, two to five. `None` where the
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

    /// How many pairs the tokens make: one of two, ten of five. `None`
    /// where the bytes are no pool.
    pub fn pairs(d: &[u8]) -> Option<u16> {
        PoolState::count(d).map(|n| (n * (n - 1) / 2) as u16)
    }

    /// The pool in `d` on one of its pairs: the first token with each
    /// after it, then the second with each after it, and so on. `None`
    /// where the bytes are no pool, or it has no such pair, a flag is not
    /// one or a factor is zero.
    pub fn decode(d: &[u8], pair: u16) -> Option<PoolState> {
        let count = PoolState::count(d)?;
        let places = (0..count)
            .flat_map(|a| (a + 1..count).map(move |b| [a, b]))
            .nth(usize::from(pair))?;
        let token = |place| PoolState::token(d, PoolState::mint_at(place));
        let mut all = [0; PoolState::MOST];
        for (place, balance) in all.iter_mut().enumerate().take(count) {
            *balance = token(place)?.balance;
        }
        let amp = |at| u16_at(d, at).map(|f| u64::from(f) * PoolState::AMP_PRECISION);
        let state = PoolState {
            vault: key_at(d, PoolState::VAULT_AT)?,
            active: bool_at(d, PoolState::ACTIVE_AT)?,
            amp: Amp {
                initial: amp(PoolState::INITIAL_AMP_AT)?,
                target: amp(PoolState::TARGET_AMP_AT)?,
                start: i64_at(d, PoolState::RAMP_START_AT)?,
                stop: i64_at(d, PoolState::RAMP_STOP_AT)?,
            },
            fee: u64_at(d, PoolState::FEE_AT)?,
            a: token(places[0])?,
            b: token(places[1])?,
            places: places.map(|place| place as u8),
            all,
            count: count as u8,
        };
        (state.a.factor != 0 && state.b.factor != 0).then_some(state)
    }
}

/// The vault's account, decoded: what a swap reads of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaultState {
    /// The address the pool program withdraws from the vault as.
    pub withdraw_authority: Address,
    /// The bump of the address the vault program signs its token accounts
    /// as.
    pub authority_bump: u8,
    pub active: bool,
    /// Whose token account of the output a share of every fee goes to.
    pub beneficiary: Address,
}

impl VaultState {
    pub const WITHDRAW_AUTHORITY_AT: usize = 40;
    pub const AUTHORITY_BUMP_AT: usize = 73;
    pub const ACTIVE_AT: usize = 74;
    pub const BENEFICIARY_AT: usize = 75;
    /// The fields up to the beneficiary's share: what is read.
    pub const MIN_LEN: usize = 115;

    pub fn decode(d: &[u8]) -> Option<VaultState> {
        if d.len() < VaultState::MIN_LEN || d.get(..8)? != VAULT_PREFIX {
            return None;
        }
        Some(VaultState {
            withdraw_authority: key_at(d, VaultState::WITHDRAW_AUTHORITY_AT)?,
            authority_bump: *d.get(VaultState::AUTHORITY_BUMP_AT)?,
            active: bool_at(d, VaultState::ACTIVE_AT)?,
            beneficiary: key_at(d, VaultState::BENEFICIARY_AT)?,
        })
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
        d[PoolState::INITIAL_AMP_AT..PoolState::INITIAL_AMP_AT + 2]
            .copy_from_slice(&50u16.to_le_bytes());
        d[PoolState::TARGET_AMP_AT..PoolState::TARGET_AMP_AT + 2]
            .copy_from_slice(&60u16.to_le_bytes());
        d[PoolState::FEE_AT..PoolState::FEE_AT + 8].copy_from_slice(&40_000u64.to_le_bytes());
        d[PoolState::TOKENS_AT..PoolState::TOKENS_AT + 4].copy_from_slice(&2u32.to_le_bytes());
        for (at, mint, balance) in [
            (PoolState::MINT_A_AT, 1u8, 7u64),
            (PoolState::MINT_B_AT, 2, 8),
        ] {
            d[at..at + 32].copy_from_slice(&[mint; 32]);
            d[at + 32] = 6;
            d[at + 33] = 1;
            d[at + 34..at + 42].copy_from_slice(&1_000u64.to_le_bytes());
            d[at + 42..at + 50].copy_from_slice(&balance.to_le_bytes());
        }
        d
    }

    /// The fields sit where the IDL's Borsh layout puts them.
    #[test]
    fn a_pool_of_two_reads_its_fields() {
        let state = PoolState::decode(&pool(), 0).unwrap();
        assert_eq!(state.balances(), [7, 8]);
        assert_eq!(PoolState::pairs(&pool()), Some(1));
        assert_eq!(PoolState::decode(&pool(), 1), None);
        assert_eq!(state.vault, Address::new_from_array([9; 32]));
        assert!(state.active);
        assert_eq!((state.amp.initial, state.amp.target), (50_000, 60_000));
        assert_eq!(state.fee, 40_000);
        assert_eq!(state.a.mint, Address::new_from_array([1; 32]));
        assert_eq!((state.a.factor, state.a.balance), (1_000, 7));
        assert_eq!(
            (state.b.decimals, state.b.up, state.b.balance),
            (6, true, 8)
        );
    }

    /// A pool of four reads each two of its tokens as a pair, in its
    /// list's order, with the balances of all four.
    #[test]
    fn a_pool_of_four_reads_each_of_its_pairs() {
        let mut d = pool();
        d.resize(PoolState::LEN + 2 * PoolState::TOKEN_LEN + 16, 0);
        d[PoolState::TOKENS_AT] = 4;
        for place in 0..4usize {
            let at = PoolState::mint_at(place);
            d.copy_within(
                PoolState::MINT_A_AT + 32..PoolState::MINT_A_AT + 42,
                at + 32,
            );
            d[at..at + 32].fill(place as u8 + 1);
            d[at + 42..at + 50].copy_from_slice(&(place as u64 + 7).to_le_bytes());
        }
        assert_eq!(PoolState::pairs(&d), Some(6));
        let places = [[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]];
        for (pair, places) in places.into_iter().enumerate() {
            let state = PoolState::decode(&d, pair as u16).unwrap();
            assert_eq!(state.places, places);
            assert_eq!(state.balances(), [7, 8, 9, 10]);
            for (token, place) in [state.a, state.b].iter().zip(places) {
                assert_eq!(token.mint, Address::new_from_array([place + 1; 32]));
                assert_eq!(token.balance, u64::from(place) + 7);
            }
        }
        assert_eq!(PoolState::decode(&d, 6), None);
    }

    /// Another count of tokens, an account too short for them, another
    /// discriminator, a flag that is not one or a factor of zero is no
    /// pool.
    #[test]
    fn what_is_not_a_pool_is_not_opened() {
        let mut long = pool();
        long.resize(1_000, 0);
        for count in [0, 1, 6] {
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
        zero[PoolState::MINT_B_AT + 34..PoolState::MINT_B_AT + 42].fill(0);
        assert_eq!(PoolState::decode(&zero, 0), None);
    }

    /// The vault's fields, past its admin.
    #[test]
    fn a_vault_reads_its_fields() {
        let mut d = vec![0u8; 147];
        d[..8].copy_from_slice(&VAULT_PREFIX);
        d[40..72].copy_from_slice(&[3; 32]);
        d[73] = 254;
        d[74] = 1;
        d[75..107].copy_from_slice(&[4; 32]);
        let vault = VaultState::decode(&d).unwrap();
        assert_eq!(vault.withdraw_authority, Address::new_from_array([3; 32]));
        assert_eq!(vault.authority_bump, 254);
        assert!(vault.active);
        assert_eq!(vault.beneficiary, Address::new_from_array([4; 32]));
        d[0] ^= 1;
        assert_eq!(VaultState::decode(&d), None);
    }
}
