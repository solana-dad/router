//! **A vault and the program's settings**, decoded without panicking.

use dad_venue::Address;

use crate::program::account;

fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..)?.first_chunk().copied()
}

fn half(data: &[u8], at: usize) -> Option<u16> {
    bytes(data, at).map(u16::from_le_bytes)
}

fn word(data: &[u8], at: usize) -> Option<u64> {
    bytes(data, at).map(u64::from_le_bytes)
}

fn address(data: &[u8], at: usize) -> Option<Address> {
    bytes(data, at).map(Address::new_from_array)
}

/// What a swap reads of a vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vault {
    pub asset: Address,
    /// The vault's account of what is not invested: what a withdrawal at
    /// once is paid from.
    pub idle: Address,
    /// All the vault has, as its strategies last reported it.
    pub total: u64,
    pub share: Address,
    /// The most a deposit leaves in it, and the second it opens to them.
    pub cap: u64,
    pub opens: u64,
    /// The seconds a withdrawal waits. Only where it is zero is there one
    /// at once.
    pub waits: u64,
    /// Whether its admin stopped deposits, and withdrawals.
    pub no_deposits: bool,
    pub no_withdrawals: bool,
    /// In basis points: of what is withdrawn, of what is deposited, and in
    /// a year of all there is (the manager's, the admin's and the
    /// protocol's together).
    pub redemption_bps: u16,
    pub issuance_bps: u16,
    pub a_year_bps: u32,
    /// The second the yearly fee was last taken at.
    pub taken: u64,
    /// The shares owed for fees and not minted, and the thousand that the
    /// first deposit leaves behind.
    pub owed: u128,
    pub dead: u64,
    /// A profit reported at `reported`, which is given out evenly over
    /// `spread` seconds.
    pub profit: u64,
    pub reported: u64,
    pub spread: u64,
}

impl Vault {
    pub const ASSET_AT: usize = 104;
    pub const SHARE_AT: usize = 272;

    pub fn decode(data: &[u8]) -> Option<Vault> {
        if !data.starts_with(&account::VAULT) {
            return None;
        }
        let stopped = half(data, 464)?;
        let fee = |at| half(data, at).filter(|bps| *bps <= 10_000);
        let a_year = [half(data, 516)?, half(data, 518)?, half(data, 526)?];
        let owed = [word(data, 576)?, word(data, 584)?, word(data, 592)?];
        Some(Vault {
            asset: address(data, Self::ASSET_AT)?,
            idle: address(data, 136)?,
            total: word(data, 168)?,
            share: address(data, Self::SHARE_AT)?,
            cap: word(data, 432)?,
            opens: word(data, 440)?,
            spread: word(data, 448)?,
            waits: word(data, 456)?,
            no_deposits: stopped & 1 != 0,
            no_withdrawals: stopped & 2 != 0,
            redemption_bps: fee(520)?,
            issuance_bps: fee(522)?,
            a_year_bps: a_year.into_iter().map(u32::from).sum(),
            taken: word(data, 568)?,
            owed: owed.into_iter().map(u128::from).sum(),
            dead: word(data, 616)?,
            profit: word(data, 672)?,
            reported: word(data, 680)?,
        })
    }
}

/// **What the program lets every vault do** (`Protocol`): deposit, and
/// withdraw.
pub fn lets(data: &[u8]) -> Option<[bool; 2]> {
    if !data.starts_with(&account::PROTOCOL) {
        return None;
    }
    let state = half(data, 40)?;
    Some([state & 2 != 0, state & 4 != 0])
}
