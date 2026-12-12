//! The `Swap` instruction. The amount it names is atoms.

use dad_venue::{AccountMeta, Address, Instruction};

use crate::program::{instruction, PROGRAM};

/// The tag, the side, the instrument, a zero limit, the input and the least output.
pub const DATA_LEN: usize = 32;
/// Where the input sits: a route's step writes the atoms there.
pub const AMOUNT_IN_AT: u16 = 16;
/// Where the least output accepted sits.
pub const MIN_OUT_AT: u16 = 24;

/// The accounts of a swap, already resolved.
#[derive(Clone, Copy)]
pub struct Accounts {
    pub market: Address,
    pub trader: Address,
    pub asset_mint: Address,
    pub crncy_mint: Address,
    pub asset_vault: Address,
    pub crncy_vault: Address,
    pub tree: Address,
    pub orders: Address,
    pub lines: Address,
    pub maps: Address,
    pub clients: Address,
    pub user_asset: Address,
    pub user_crncy: Address,
    pub asset_program: Address,
    pub crncy_program: Address,
}

/// Spend exactly `amount_in` and take at least `min_out`. `buying` spends the currency.
pub fn swap(
    a: &Accounts,
    instr_id: u32,
    amount_in: u64,
    min_out: u64,
    buying: bool,
) -> Instruction {
    let ro = |key: Address| AccountMeta::new_readonly(key, false);
    let wr = |key: Address| AccountMeta::new(key, false);
    let mut data = [0u8; DATA_LEN];
    data[0] = instruction::SWAP[0];
    data[1] = u8::from(buying);
    data[4..8].copy_from_slice(&instr_id.to_le_bytes());
    data[16..24].copy_from_slice(&amount_in.to_le_bytes());
    data[24..32].copy_from_slice(&min_out.to_le_bytes());
    let mut accounts = vec![
        AccountMeta::new(a.trader, true),
        ro(a.asset_mint),
        ro(a.crncy_mint),
        wr(a.asset_vault),
        wr(a.crncy_vault),
        wr(a.market),
        wr(a.tree),
        wr(a.orders),
        wr(a.lines),
        wr(a.maps),
        wr(a.clients),
        wr(a.user_asset),
        wr(a.user_crncy),
        ro(a.asset_program),
    ];
    if a.asset_program != a.crncy_program {
        accounts.push(ro(a.crncy_program));
    }
    Instruction {
        program_id: PROGRAM,
        accounts,
        data: data.to_vec(),
    }
}
