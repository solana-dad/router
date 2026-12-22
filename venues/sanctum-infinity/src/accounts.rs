//! **The pool's accounts**, decoded without panicking: the list of its
//! tokens, its state, and the slab of its fees.

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda;
use dad_venue::Address;

use crate::program::{Calculator, CALCULATORS, INF, PRICING, SOL_CALCULATOR, STATE};

fn word(data: &[u8], at: usize) -> Option<u64> {
    data.get(at..)?
        .first_chunk()
        .copied()
        .map(u64::from_le_bytes)
}

fn address(data: &[u8], at: usize) -> Option<Address> {
    data.get(at..)?
        .first_chunk()
        .copied()
        .map(Address::new_from_array)
}

/// **A token of the list.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// Its place in the list.
    pub place: u32,
    /// No swap may bring more of it in.
    pub closed: bool,
    /// The bump of the account the pool holds it in.
    pub bump: u8,
    /// What the pool counted its holding to be worth, in lamports, the last
    /// time it looked.
    pub counted: u64,
    pub mint: Address,
    /// The program that says what it is worth.
    pub calculator: Address,
}

impl Token {
    /// The length of an entry of the list.
    pub const LEN: usize = 80;
    const MINT_AT: usize = 16;

    fn decode(place: usize, entry: &[u8; Token::LEN]) -> Option<Token> {
        Some(Token {
            place: u32::try_from(place).ok()?,
            closed: entry[0] != 0,
            bump: entry[1],
            counted: word(entry, 8)?,
            mint: address(entry, Token::MINT_AT)?,
            calculator: address(entry, 48)?,
        })
    }

    /// Where the pool holds it: the state's token account, made with the
    /// bump the list carries. Every token of the list is the SPL Token
    /// program's.
    pub fn reserve(&self) -> Option<Address> {
        let seeds: [&[u8]; 4] = [
            STATE.as_ref(),
            TOKEN_PROGRAM.as_ref(),
            self.mint.as_ref(),
            &[self.bump],
        ];
        pda::create(&seeds, &ASSOCIATED_TOKEN_PROGRAM)
    }

    /// The program that values it, where it is one of the three for stake
    /// pools' tokens.
    pub fn staked(&self) -> Option<&'static Calculator> {
        CALCULATORS.iter().find(|c| c.program == self.calculator)
    }
}

/// **The list of the pool's tokens**, wrapped SOL one of them.
#[derive(Debug, Clone, Copy)]
pub struct List<'a> {
    tokens: &'a [[u8; Token::LEN]],
    /// Wrapped SOL, wherever it is.
    pub sol: Token,
}

impl<'a> List<'a> {
    /// `None` for an account that is not whole entries, or none of which is
    /// wrapped SOL at its own worth.
    pub fn decode(data: &'a [u8]) -> Option<List<'a>> {
        let (tokens, rest) = data.as_chunks::<{ Token::LEN }>();
        let place = tokens
            .iter()
            .position(|token| token[Token::MINT_AT..].starts_with(WRAPPED_SOL_MINT.as_ref()))?;
        let sol = Token::decode(place, &tokens[place])?;
        let list = rest.is_empty() && sol.calculator == SOL_CALCULATOR;
        list.then_some(List { tokens, sol })
    }

    /// The number of its tokens.
    pub fn count(&self) -> usize {
        self.tokens.len()
    }

    /// The token at `place`.
    pub fn token(&self, place: usize) -> Option<Token> {
        Token::decode(place, self.tokens.get(place)?)
    }
}

/// **The pool's state**: what it counts to have, whose it is, and how fast
/// what it earned is given to who holds INF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    /// What everything it holds is worth, in lamports.
    pub total: u64,
    /// What it earned and has not given yet, part of the total.
    pub withheld: u64,
    /// What it owes Sanctum, part of the total.
    pub owed: u64,
    /// Sanctum's part of what is given, in billionths.
    pub fee: u32,
    /// The part of what is withheld that is given a slot, over 2^63.
    pub release: u64,
    /// The slot it last gave some at.
    pub released: u64,
    pub disabled: bool,
    pub rebalancing: bool,
}

impl State {
    pub const LEN: usize = 240;
    /// The one layout the program has.
    const VERSION: u8 = 2;

    /// `None` for an account of another length or version, and for a pool
    /// that another program prices or whose own token is not INF.
    pub fn decode(data: &[u8]) -> Option<State> {
        if data.len() != State::LEN || data[12] != State::VERSION {
            return None;
        }
        if address(data, 112)? != PRICING || address(data, 144)? != INF {
            return None;
        }
        Some(State {
            total: word(data, 0)?,
            fee: u32::from_le_bytes(*data.get(8..)?.first_chunk()?),
            disabled: data[13] != 0,
            rebalancing: data[14] != 0,
            release: word(data, 208)?,
            withheld: word(data, 216)?,
            owed: word(data, 224)?,
            released: word(data, 232)?,
        })
    }
}

/// **The fee a token carries**, in billionths of what a swap is worth: one
/// as it comes in, one as it goes out, either less than nothing where the
/// pool wants the swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fees {
    pub input: i32,
    pub output: i32,
}

/// The fees of `mint` on the slab, whose entries are in the order of the
/// mints' bytes. `None` where it has none: it is not traded.
pub fn fees_of(slab: &[u8], mint: &Address) -> Option<Fees> {
    const HEAD: usize = 32;
    const ENTRY: usize = 40;
    let (entries, _) = slab.get(HEAD..)?.as_chunks::<ENTRY>();
    let at = entries
        .binary_search_by(|entry| entry[..32].cmp(mint.as_ref()))
        .ok()?;
    let nanos = |from: usize| Some(i32::from_le_bytes(*entries[at].get(from..)?.first_chunk()?));
    Some(Fees {
        input: nanos(32)?,
        output: nanos(36)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mint's fees are found wherever it is on the slab, and one that is
    /// not there has none.
    #[test]
    fn a_mints_fees_are_the_ones_beside_it() {
        let mut slab = vec![9u8; 32];
        for n in 1..=5u8 {
            slab.extend([2 * n; 32]);
            slab.extend((i32::from(n) - 3).to_le_bytes());
            slab.extend(i32::from(n).to_le_bytes());
        }
        for n in 1..=5u8 {
            let fees = fees_of(&slab, &Address::new_from_array([2 * n; 32]));
            let (input, output) = (i32::from(n) - 3, i32::from(n));
            assert_eq!(fees, Some(Fees { input, output }));
        }
        for n in [1u8, 5, 11] {
            assert_eq!(fees_of(&slab, &Address::new_from_array([n; 32])), None);
        }
        assert_eq!(fees_of(&slab[..20], &Address::default()), None);
    }

    /// A list is whole entries, wrapped SOL among them wherever it is.
    #[test]
    fn a_list_has_wrapped_sol_in_it() {
        let mut data = vec![0u8; 3 * Token::LEN];
        data[0] = 1;
        data[81] = 255;
        data[96..128].copy_from_slice(WRAPPED_SOL_MINT.as_ref());
        data[128..160].copy_from_slice(SOL_CALCULATOR.as_ref());
        let list = List::decode(&data).unwrap();
        assert_eq!((list.count(), list.sol.place, list.sol.bump), (3, 1, 255));
        assert!(!list.sol.closed && list.token(0).unwrap().closed);
        assert_eq!(list.token(3), None);
        assert!(List::decode(&data[..239]).is_none() && List::decode(&data[..80]).is_none());
        data[128] ^= 1;
        assert!(List::decode(&data).is_none() && List::decode(&[]).is_none());
    }
}
