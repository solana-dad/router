//! **The programs' addresses, the seed of a pool's authority, and the first
//! byte of each instruction.** Three deploys of one source, the same bytes
//! today: a pool is one program's, by who owns its account.

use dad_token::pda;
use dad_venue::Address;

/// The SPL stake pool program.
pub const PROGRAM: Address = Address::from_str_const("SPoo1Ku8WFXoNDMHPsrGSTSG1Y47rzgn41SLUNakuHy");

/// The Stake program, which a withdrawal calls.
pub const STAKE_PROGRAM: Address =
    Address::from_str_const("Stake11111111111111111111111111111111111111");
/// The two sysvars a withdrawal hands it.
pub const CLOCK: Address = Address::from_str_const("SysvarC1ock11111111111111111111111111111111");
pub const STAKE_HISTORY: Address =
    Address::from_str_const("SysvarStakeHistory1111111111111111111111111");

/// **What a pool signs for its reserve and its mint with**, made with the
/// bump its account carries. `None` where the bump gives no address.
pub fn authority(pool: &Address, bump: u8, program: &Address) -> Option<Address> {
    pda::create(&[pool.as_ref(), b"withdraw", &[bump]], program)
}

/// The first byte of the program's instructions.
pub mod instruction {
    /// `DepositSolWithSlippage`: SOL in, the pool's token out.
    pub const DEPOSIT: [u8; 1] = [25];
    /// `WithdrawSolWithSlippage`: the pool's token in, SOL out.
    pub const WITHDRAW: [u8; 1] = [26];
    /// `DepositSol` and `WithdrawSol`: the same with no least output.
    pub const DEPOSIT_UNBOUND: [u8; 1] = [14];
    pub const WITHDRAW_UNBOUND: [u8; 1] = [16];
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The authority of the largest pool there is, as the chain has it.
    #[test]
    fn a_pools_authority_is_at_its_bumps_address() {
        let key = Address::from_str_const;
        let pool = key("Jito4APyf642JPZPx3hGc6WWJ8zPKtRbRs4P815Awbb");
        let (found, bump) = pda::find(&[pool.as_ref(), b"withdraw"], &PROGRAM).unwrap();
        assert_eq!(found, key("6iQKfEyhr3bZMotVkW6beNZz5CPAkiwvgV2CTje9pVSS"));
        assert_eq!(authority(&pool, bump, &PROGRAM), Some(found));
    }
}
