//! The `Swap` instruction. The amount it names is atoms.

use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PROGRAM};

/// The tag, two amounts, and two flags.
pub const DATA_LEN: usize = 19;
/// Where the input sits: a route's step writes the atoms there.
pub const AMOUNT_IN_AT: u16 = 1;
/// Where the least output accepted sits.
pub const MIN_OUT_AT: u16 = 9;

/// The system program, which the swap names even when it creates nothing.
const SYSTEM: Address = Address::new_from_array([0; 32]);

/// The accounts of a swap, already resolved. The quote's token program is
/// named when it is not the base's. A mint of Token-2022 is named after
/// its program: the program refuses to move such a mint's tokens without
/// it (`IncorrectAccount`, 17), and tells a mint from a program by the
/// account's owner.
#[derive(Clone, Copy)]
pub struct Accounts {
    pub market: Address,
    pub trader: Address,
    pub trader_base: Address,
    pub trader_quote: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub base_program: Address,
    pub quote_program: Address,
    /// The base mint, where the swap must name it (Token-2022).
    pub base_mint: Option<Address>,
    /// The quote mint, where the swap must name it (Token-2022).
    pub quote_mint: Option<Address>,
}

/// Give exactly `amount_in` of the base when `base_in`, and take at least
/// `min_out`.
pub fn swap(a: &Accounts, amount_in: u64, min_out: u64, base_in: bool) -> Instruction {
    let ro = |key: Address| AccountMeta::new_readonly(key, false);
    let wr = |key: Address| AccountMeta::new(key, false);
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(&instruction::SWAP);
    data.extend_from_slice(&amount_in.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    data.push(u8::from(base_in));
    data.push(1); // exact in
    let mut accounts = vec![
        // Writable: where the market lacks the free blocks a swap needs,
        // the program grows it at the trader's rent ("Payer is not
        // writable" otherwise).
        AccountMeta::new(a.trader, true),
        wr(a.market),
        ro(SYSTEM),
        wr(a.trader_base),
        wr(a.trader_quote),
        wr(a.base_vault),
        wr(a.quote_vault),
        ro(a.base_program),
    ];
    if let Some(mint) = a.base_mint {
        accounts.push(ro(mint));
    }
    if a.base_program != a.quote_program {
        accounts.push(ro(a.quote_program));
    }
    if let Some(mint) = a.quote_mint {
        accounts.push(ro(mint));
    }
    Instruction {
        program_id: PROGRAM,
        accounts,
        data,
    }
}
