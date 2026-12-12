//! **The addresses of the chain itself**: the programs and sysvars a module
//! or an assembler names that belong to no venue.

use dad_venue::Address;

/// The System program.
pub const SYSTEM_PROGRAM: Address = Address::from_str_const("11111111111111111111111111111111");

/// The SPL Token program.
pub const TOKEN_PROGRAM: Address =
    Address::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");

/// The Token-2022 program.
pub const TOKEN_2022_PROGRAM: Address =
    Address::from_str_const("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");

/// The Associated Token Account program.
pub const ASSOCIATED_TOKEN_PROGRAM: Address =
    Address::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");

/// The Compute Budget program.
pub const COMPUTE_BUDGET_PROGRAM: Address =
    Address::from_str_const("ComputeBudget111111111111111111111111111111");

/// The mint of wrapped SOL: the name native SOL has in a route.
pub const WRAPPED_SOL_MINT: Address =
    Address::from_str_const("So11111111111111111111111111111111111111112");

/// The mint of wrapped SOL under Token-2022: another mint than
/// [`WRAPPED_SOL_MINT`], with its own accounts.
pub const WRAPPED_SOL_MINT_2022: Address =
    Address::from_str_const("9pan9bMn5HatX4EJdBwg9VgCa7Uz5HL8N1m5D3NdXejP");

/// The `Rent` sysvar.
pub const RENT_SYSVAR: Address =
    Address::from_str_const("SysvarRent111111111111111111111111111111111");

/// The `Clock` sysvar.
pub const CLOCK_SYSVAR: Address =
    Address::from_str_const("SysvarC1ock11111111111111111111111111111111");

/// The `Instructions` sysvar.
pub const INSTRUCTIONS_SYSVAR: Address =
    Address::from_str_const("Sysvar1nstructions1111111111111111111111111");

/// `true` for the two programs a mint or a token account can belong to.
pub fn is_token_program(program: &Address) -> bool {
    *program == TOKEN_PROGRAM || *program == TOKEN_2022_PROGRAM
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A base58 literal decodes to something whatever it says. These are held
    /// to what does not come from the literal: the System program is the
    /// zero key, and no two of the others are one address.
    #[test]
    fn the_addresses_are_distinct_and_system_is_zero() {
        assert_eq!(SYSTEM_PROGRAM, Address::default());
        let all = [
            SYSTEM_PROGRAM,
            TOKEN_PROGRAM,
            TOKEN_2022_PROGRAM,
            ASSOCIATED_TOKEN_PROGRAM,
            COMPUTE_BUDGET_PROGRAM,
            WRAPPED_SOL_MINT,
            RENT_SYSVAR,
            CLOCK_SYSVAR,
            INSTRUCTIONS_SYSVAR,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in all.iter().skip(i + 1) {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn a_token_program_is_one_of_the_two() {
        assert!(is_token_program(&TOKEN_PROGRAM));
        assert!(is_token_program(&TOKEN_2022_PROGRAM));
        assert!(!is_token_program(&ASSOCIATED_TOKEN_PROGRAM));
        assert!(!is_token_program(&SYSTEM_PROGRAM));
    }
}
