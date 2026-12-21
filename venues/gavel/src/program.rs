//! **The program's address, its log authority, the seeds of its vaults and
//! the tag of its swap.**
//!
//! Read from the program's source (`Ellipsis-Labs/plasma`, `program/src`),
//! the build the module was proved on.

use dad_token::pda;
use dad_venue::Address;

/// The Plasma program, which Gavel trades on.
pub const PROGRAM: Address = Address::from_str_const("srAMMzfVHVAtgSJc8iH6CfKzuWuUTzLHVCE81QU1rgi");

/// **The log authority**: the program's address of the seed `log`, which
/// every instruction names second and signs its event records as.
pub const LOG_AUTHORITY: Address =
    Address::from_str_const("37zgQb6PjFuxah6R8CTk67gEvLrpqPQ61E7vh9ARPGFD");

/// The slots of a leader's window (`LEADER_SLOT_WINDOW`): a pool takes a
/// snapshot of its reserves at the first swap or deposit of each window.
pub const LEADER_SLOT_WINDOW: u64 = 4;

/// The seeds of the program's addresses.
pub mod seed {
    /// The log authority: this seed alone.
    pub const LOG: &[u8] = b"log";
    /// A pool's vault of a mint: this seed, the pool and the mint, with
    /// the bump the pool's account keeps.
    pub const VAULT: &[u8] = b"vault";
}

/// **The vault of `mint` of the pool at `pool`, made with `bump`**: the
/// token account the program created for it, which is its own owner.
/// `None` where the bump gives no address.
pub fn vault(pool: &Address, mint: &Address, bump: u8) -> Option<Address> {
    pda::create(
        &[seed::VAULT, pool.as_ref(), mint.as_ref(), &[bump]],
        &PROGRAM,
    )
}

/// The first byte of an instruction's data: the program's tag for it.
pub mod instruction {
    /// `Swap` (`PlasmaInstruction::Swap`, tag 0): a side and a swap type,
    /// an exact input with its least output or an exact output with its
    /// most input.
    pub const SWAP: [u8; 1] = [0];
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The log authority is the program's address of its one seed, as the
    /// source declares it (`plasma_log_authority`).
    #[test]
    fn the_log_authority_is_the_address_of_its_seed() {
        let (found, _) = pda::find(&[seed::LOG], &PROGRAM).unwrap();
        assert_eq!(found, LOG_AUTHORITY);
    }

    /// A vault is the address of its seed, the pool and the mint, at the
    /// bump the program found for them.
    #[test]
    fn a_vault_is_derived_from_its_seed_the_pool_and_the_mint() {
        let pool = Address::new_from_array([7; 32]);
        let mint = Address::new_from_array([9; 32]);
        let (found, bump) =
            pda::find(&[seed::VAULT, pool.as_ref(), mint.as_ref()], &PROGRAM).unwrap();
        assert_eq!(vault(&pool, &mint, bump), Some(found));
    }
}
