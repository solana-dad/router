//! **The one instruction of a swap.** It takes an amount of dollars, and no
//! least output.
//!
//! ```text
//! swap @0, dollars: u64 @8, accounts passed on: u8 @16
//! ```

use dad_token::address::{SYSTEM_PROGRAM, TOKEN_2022_PROGRAM};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, Dollar, M, M_ACCOUNT, POOL, PROGRAM};

/// Where the dollars sit.
pub const DOLLARS_AT: u16 = 8;
/// Where the input is written that the program does not read: after its own
/// arguments ([`swap`]).
pub const UNREAD_INPUT_AT: u16 = 17;

/// **A swap of `dollars`** by `trader`, from `source` into `destination`.
///
/// Where an atom of the input is not a dollar's, `unread` is what goes in, in
/// atoms, after the program's arguments, which it does not read: a route
/// writes what the step before delivered there, and not over the dollars.
pub fn swap(
    [from, to]: [&Dollar; 2],
    trader: Address,
    [source, destination]: [Address; 2],
    dollars: u64,
    unread: Option<u64>,
) -> Instruction {
    let write = |key| AccountMeta::new(key, false);
    let read = |key| AccountMeta::new_readonly(key, false);
    let mut data = Vec::with_capacity(25);
    data.extend(instruction::SWAP);
    data.extend(dollars.to_le_bytes());
    data.push(0);
    data.extend(unread.iter().flat_map(|input| input.to_le_bytes()));
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new_readonly(trader, true),
            // Nobody else's leave to burn or to mint: the program's own.
            read(PROGRAM),
            read(PROGRAM),
            read(POOL),
            write(from.global),
            write(to.global),
            write(from.mint),
            write(to.mint),
            read(M),
            write(source),
            write(destination),
            write(M_ACCOUNT),
            read(from.vault_authority),
            read(to.vault_authority),
            read(from.mint_authority),
            read(to.mint_authority),
            write(from.vault),
            write(to.vault),
            read(from.token_program),
            read(to.token_program),
            read(TOKEN_2022_PROGRAM),
            read(from.program),
            read(to.program),
            read(SYSTEM_PROGRAM),
        ],
        data,
    }
}
