//! **A swap, as the program's instruction.** Every one has the same data:
//! which swap, what goes in, and the least that comes out. Each kind names
//! its own accounts, in its own order.

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction};

use crate::price::Way;
use crate::program::{
    instruction, usdc, Backing, EVENTS, HYLO, HYUSD, HYUSD_AUTH, HYUSD_FEES, HYUSD_FEE_AUTH,
    PROGRAM, USDC_PAIR,
};

/// The length of the instruction's data.
pub const DATA_LEN: usize = 35;
/// Where the amount in sits, and whether a least output follows.
pub const AMOUNT_AT: u16 = 8;
pub const BOUND_AT: u8 = 16;
/// The least output, then what of it may be missing: nothing.
pub const LEAST_AT: u16 = 17;
pub const MISSING_AT: u8 = 26;

/// The accounts of the swap that names the most: hyUSD for USDC.
const MOST_ACCOUNTS: usize = 18;
/// The power of ten of what may be missing.
const FOUR: i8 = -4;

/// **Which swap**, of what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Swap {
    /// Of a token with a pair of its own.
    Pair(&'static Backing, Way),
    /// Of a staked SOL.
    Staked(&'static Backing, Way),
    /// USDC in, hyUSD out, and back.
    MintUsdc,
    RedeemUsdc,
}

/// Who trades, and what a swap reads beside what it is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ends {
    pub trader: Address,
    /// The token accounts: who pays, and who is paid.
    pub source: Address,
    pub destination: Address,
    /// The account of Pyth's price.
    pub oracle: Address,
}

/// The swap of `amount` for `least` at the least, of a token of `decimals`.
/// The trader alone signs.
pub fn swap(swap: &Swap, ends: &Ends, amount: u64, least: u64, decimals: u8) -> Instruction {
    let mut data = Vec::with_capacity(DATA_LEN);
    data.extend_from_slice(tag(swap));
    data.extend_from_slice(&amount.to_le_bytes());
    data.push(1);
    data.extend_from_slice(&least.to_le_bytes());
    data.push(decimals.wrapping_neg());
    data.extend_from_slice(&0u64.to_le_bytes());
    data.extend_from_slice(&FOUR.to_le_bytes());
    let mut accounts = Vec::with_capacity(MOST_ACCOUNTS);
    accounts.push(signer(ends.trader, swap));
    match swap {
        Swap::Pair(of, way) => pair(&mut accounts, of, *way, ends),
        Swap::Staked(of, way) => staked(&mut accounts, of, *way, ends),
        Swap::MintUsdc => dollars(&mut accounts, ends, [ends.destination, ends.source]),
        Swap::RedeemUsdc => dollars(&mut accounts, ends, [ends.source, ends.destination]),
    }
    accounts.extend([TOKEN_PROGRAM, EVENTS, PROGRAM].map(read));
    Instruction {
        program_id: PROGRAM,
        accounts,
        data,
    }
}

fn read(key: Address) -> AccountMeta {
    AccountMeta::new_readonly(key, false)
}

fn write(key: Address) -> AccountMeta {
    AccountMeta::new(key, false)
}

/// The trader, whom some of the swaps ask for as an account they write.
fn signer(trader: Address, swap: &Swap) -> AccountMeta {
    match swap {
        Swap::Pair(..) | Swap::Staked(..) => AccountMeta::new(trader, true),
        Swap::MintUsdc | Swap::RedeemUsdc => AccountMeta::new_readonly(trader, true),
    }
}

fn tag(swap: &Swap) -> &'static [u8; 8] {
    use instruction::*;
    match swap {
        Swap::Pair(_, way) => match way {
            Way::MintStable => &MINT_STABLE,
            Way::RedeemStable => &REDEEM_STABLE,
            Way::MintLever => &MINT_LEVER,
            Way::RedeemLever => &REDEEM_LEVER,
        },
        Swap::Staked(_, way) => match way {
            Way::MintStable => &MINT_STABLE_STAKED,
            Way::RedeemStable => &REDEEM_STABLE_STAKED,
            Way::MintLever => &MINT_LEVER_STAKED,
            Way::RedeemLever => &REDEEM_LEVER_STAKED,
        },
        Swap::MintUsdc => &MINT_STABLE_USDC,
        Swap::RedeemUsdc => &REDEEM_STABLE_USDC,
    }
}

/// The accounts of hyUSD for USDC, or back, between the trader and the three
/// every swap ends with: the trader's are hyUSD's, then USDC's.
fn dollars(accounts: &mut Vec<AccountMeta>, ends: &Ends, theirs: [Address; 2]) {
    accounts.extend([
        read(HYLO),
        write(USDC_PAIR),
        read(HYUSD_AUTH),
        read(usdc::VAULT_AUTH),
        read(usdc::FEE_AUTH),
        read(HYUSD_FEE_AUTH),
        write(usdc::VAULT),
        write(usdc::FEES),
        write(HYUSD_FEES),
        write(theirs[0]),
        write(theirs[1]),
        write(HYUSD),
        read(usdc::MINT),
        read(ends.oracle),
    ]);
}

/// The token a swap of `way` mints or burns, and who mints it.
fn minted(of: &Backing, way: Way) -> (Address, Address) {
    match way {
        Way::MintStable | Way::RedeemStable => (HYUSD, HYUSD_AUTH),
        _ => (of.lever, of.lever_auth),
    }
}

/// Whether a swap of `way` mints a token, and not burns it.
fn mints(way: Way) -> bool {
    matches!(way, Way::MintStable | Way::MintLever)
}

/// The same, of a token with a pair of its own.
fn pair(accounts: &mut Vec<AccountMeta>, of: &Backing, way: Way, ends: &Ends) {
    let (token, authority) = minted(of, way);
    accounts.extend([read(HYLO), write(of.account)]);
    accounts.extend(mints(way).then_some(read(authority)));
    accounts.extend([
        read(of.vault_auth),
        read(of.fee_auth),
        write(of.vault),
        write(of.fee_vault),
        write(ends.source),
        write(ends.destination),
        read(of.mint),
        write(token),
        read(ends.oracle),
    ]);
}

/// The same, of staked SOL.
fn staked(accounts: &mut Vec<AccountMeta>, of: &Backing, way: Way, ends: &Ends) {
    let (token, authority) = minted(of, way);
    accounts.extend([write(HYLO), read(of.fee_auth), read(of.vault_auth)]);
    accounts.extend(mints(way).then_some(read(authority)));
    accounts.extend([
        write(of.fee_vault),
        write(of.vault),
        read(of.account),
        write(ends.source),
        write(ends.destination),
    ]);
    accounts.extend(match mints(way) {
        true => [read(of.mint), write(token)],
        false => [write(token), read(of.mint)],
    });
    accounts.push(read(ends.oracle));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::{PAIRS, STAKED};

    /// The amount and the least output are where the constants say, nothing
    /// of the least may be missing, and the trader alone signs; each swap
    /// names as many accounts as the program asks.
    #[test]
    fn a_swap_says_its_amount_and_its_least_output() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let ends = Ends {
            trader: key(1),
            source: key(2),
            destination: key(3),
            oracle: key(4),
        };
        let (pair, staked) = (&PAIRS[0], &STAKED);
        let ways = [
            (Way::MintStable, 16, 16),
            (Way::RedeemStable, 15, 15),
            (Way::MintLever, 16, 16),
            (Way::RedeemLever, 15, 15),
        ];
        let mut swaps = vec![(Swap::MintUsdc, 18), (Swap::RedeemUsdc, 18)];
        for (way, of_pair, of_staked) in ways {
            swaps.push((Swap::Pair(pair, way), of_pair));
            swaps.push((Swap::Staked(staked, way), of_staked));
        }
        for (which, accounts) in swaps {
            let ix = swap(&which, &ends, 0x0102_0304, 0x1112_1314, 8);
            assert_eq!(ix.data.len(), DATA_LEN);
            let word = |at: usize| u64::from_le_bytes(ix.data[at..at + 8].try_into().unwrap());
            assert_eq!(word(AMOUNT_AT.into()), 0x0102_0304);
            assert_eq!(ix.data[usize::from(BOUND_AT)], 1);
            assert_eq!(word(LEAST_AT.into()), 0x1112_1314);
            assert_eq!(ix.data[25] as i8, -8);
            assert_eq!(word(MISSING_AT.into()), 0);
            assert_eq!(ix.accounts.len(), accounts, "{which:?}");
            let signers = ix.accounts.iter().filter(|meta| meta.is_signer).count();
            assert!(signers == 1 && ix.accounts[0].is_signer);
        }
    }
}
