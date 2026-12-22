//! **The program's address, the addresses it signs and keeps its state
//! at, and the discriminator of its swap**, from the IDL it published on
//! chain.

use dad_token::pda;
use dad_venue::Address;

/// The program.
pub const PROGRAM: Address = Address::from_str_const("ghosty4ZU1Qk1HN7Ymz4pZ15QfspzJZgSYFkdKN6ZLK");

/// **The exchange**: the one account every pair trades under, at the
/// address of the seed `exchange_state`. Every swap writes it (the fees it
/// has taken).
pub const EXCHANGE: Address =
    Address::from_str_const("29rqYq5idSQWyJQTFFtFAWJChgsAhwLyv5L9atuiiw1M");

/// The address of the pair of `x` and `y`, in the order its account
/// names them, made with `bump`. `None` where the bump gives no address.
pub fn pair(x: &Address, y: &Address, bump: u8) -> Option<Address> {
    pda::create(&[b"pair_state", x.as_ref(), y.as_ref(), &[bump]], &PROGRAM)
}

/// **What the program keeps of the token `mint`**, whatever the pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// The account that lists the token.
    pub state: Address,
    /// The token account every pair of the token pays from and into.
    pub vault: Address,
}

impl Token {
    /// Both addresses, derived. `None` where a seed gives none.
    pub fn of(mint: &Address) -> Option<Token> {
        let at = |seed: &[u8]| pda::find(&[seed, mint.as_ref()], &PROGRAM).map(|(key, _)| key);
        Some(Token {
            state: at(b"token_state")?,
            vault: at(b"token_vault")?,
        })
    }
}

/// The Anchor discriminators of the program's instructions.
pub mod instruction {
    /// `swap`: an exact input and the least output accepted.
    pub const SWAP: [u8; 8] = [248, 198, 158, 145, 225, 117, 135, 200];
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The exchange is at the address of its seed.
    #[test]
    fn the_exchange_is_at_its_seeds_address() {
        let (found, _) = pda::find(&[b"exchange_state"], &PROGRAM).unwrap();
        assert_eq!(found, EXCHANGE);
    }

    /// USDC's accounts, as the chain has them.
    #[test]
    fn a_tokens_accounts_are_derived_from_its_mint() {
        let usdc = Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
        let token = Token::of(&usdc).unwrap();
        assert_eq!(
            [token.state.to_string(), token.vault.to_string()],
            [
                "AyFe42bzURTWM6FnaL523cDXqdJtASc9agZ7KWsNMsUw",
                "A2n9S1rFa3R3Bb4fGJTcze3d2ZYmaZR6mrjvMoEKDBP6"
            ]
        );
    }
}
