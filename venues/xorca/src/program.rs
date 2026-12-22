//! **The program's addresses**: it has one staking state, one vault and two
//! mints, constants of its source, and one instruction that swaps.

use dad_venue::Address;

/// The program.
pub const PROGRAM: Address = Address::from_str_const("StaKE6XNKVVhG8Qu9hDJBqCW3eRe7MDGLz17nJZetLT");

/// The staking state: the program's address of the seed `state`.
pub const STATE: Address = Address::from_str_const("CSqKhyW1cpdyjheAx5HXx4ibcnYrzpL5JywEMAkZixBK");

/// The state's associated token account of ORCA, which backs every xORCA.
pub const VAULT: Address = Address::from_str_const("Ce5j11WAsSzM3nkzrw4Kw6v6ic3nbyqpv5eywjYKeKc5");

/// The token that is staked.
pub const ORCA: Address = Address::from_str_const("orcaEKTdK7LKz57vaAYr9QeNsVEPfiu6QeMU1kektZE");

/// The token a stake is paid in.
pub const XORCA: Address = Address::from_str_const("xorcaYqbXUNz3474ubUMJAdu2xgPsew3rUCe5ughT3N");

/// The first byte of the program's instructions.
pub mod instruction {
    /// `stake`: ORCA in, xORCA minted.
    pub const STAKE: [u8; 1] = [0];
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::address::TOKEN_PROGRAM;
    use dad_token::pda;

    /// The two addresses are the ones the program derives.
    #[test]
    fn the_state_and_the_vault_are_derived() {
        assert_eq!(
            pda::find(&[b"state"], &PROGRAM).map(|(at, _)| at),
            Some(STATE)
        );
        assert_eq!(pda::ata(&STATE, &TOKEN_PROGRAM, &ORCA), Some(VAULT));
    }
}
