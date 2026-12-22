//! **The staking state**, decoded without panicking.

/// The first byte of the staking state's account.
pub const STATE_PREFIX: [u8; 1] = [1];

/// What a stake reads of the staking state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    /// What of the vault is owed to those who unstaked, and backs no xORCA.
    pub escrowed: u64,
}

impl State {
    /// The length of its account.
    pub const LEN: usize = 2048;
    const ESCROWED_AT: usize = 8;

    /// `None` for an account of another shape.
    pub fn decode(data: &[u8]) -> Option<State> {
        if data.len() != State::LEN || !data.starts_with(&STATE_PREFIX) {
            return None;
        }
        let escrowed = data[State::ESCROWED_AT..].first_chunk().copied()?;
        Some(State {
            escrowed: u64::from_le_bytes(escrowed),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The escrow is where the program writes it; another shape is no
    /// staking state.
    #[test]
    fn the_state_is_read_where_it_is_written() {
        let mut d = vec![0u8; State::LEN];
        assert_eq!(State::decode(&d), None);
        d[0] = 1;
        d[8..16].copy_from_slice(&7u64.to_le_bytes());
        assert_eq!(State::decode(&d), Some(State { escrowed: 7 }));
        assert_eq!(State::decode(&d[..State::LEN - 1]), None);
    }
}
