//! **The accounts of a pool**, decoded without panicking: the pool's own,
//! and the list of its validators.
//!
//! A pool's account is written in borsh: past its first fields the place of
//! each depends on which of the ones before are there.

use dad_venue::Address;

/// The first byte of a pool's account, and of its list's.
pub const POOL_TYPE: u8 = 1;
const LIST_TYPE: u8 = 2;

/// **A fee**, as a part: nothing where either number is zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fee {
    pub numerator: u64,
    pub denominator: u64,
}

/// What a swap reads of a stake pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StakePool {
    /// The bump of its authority ([`crate::program::authority`]).
    pub bump: u8,
    pub validators: Address,
    pub reserve: Address,
    pub mint: Address,
    pub fee_account: Address,
    pub token_program: Address,
    /// The lamports it has, at stake and in its reserve, but for the rent
    /// of its reserve; and the tokens there are.
    pub lamports: u64,
    pub supply: u64,
    /// The epoch those two were last counted in.
    pub epoch: u64,
    /// Who must sign a deposit of SOL, where someone must.
    pub deposit_authority: Option<Address>,
    pub deposit_fee: Fee,
    /// The part of a deposit's fee its referrer gets, in hundredths.
    pub referral: u8,
    /// Who must sign a withdrawal of SOL, where someone must.
    pub withdraw_authority: Option<Address>,
    pub withdraw_fee: Fee,
    /// The fee on a withdrawal of stake, which no swap here pays: what
    /// another program that values the token takes off it.
    pub stake_withdraw_fee: Fee,
}

/// The bytes of an account, taken in order.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn word(&mut self) -> Option<u64> {
        word(self.take(8)?, 0)
    }

    fn address(&mut self) -> Option<Address> {
        self.take(32)?
            .first_chunk()
            .copied()
            .map(Address::new_from_array)
    }

    /// The denominator is written first.
    fn fee(&mut self) -> Option<Fee> {
        let denominator = self.word()?;
        let numerator = self.word()?;
        Some(Fee {
            numerator,
            denominator,
        })
    }

    fn authority(&mut self) -> Option<Option<Address>> {
        match self.byte()? {
            0 => Some(None),
            1 => self.address().map(Some),
            _ => None,
        }
    }

    /// A fee that waits for a later epoch, where one does.
    fn skip_next_fee(&mut self) -> Option<()> {
        match self.byte()? {
            0 => Some(()),
            1 | 2 => self.fee().map(|_| ()),
            _ => None,
        }
    }
}

fn word(data: &[u8], at: usize) -> Option<u64> {
    data.get(at..)?
        .first_chunk()
        .copied()
        .map(u64::from_le_bytes)
}

impl StakePool {
    /// The length of every pool's account.
    pub const LEN: usize = 611;
    pub const MINT_AT: usize = 162;

    /// `None` for an account of another kind, length or shape.
    pub fn decode(data: &[u8]) -> Option<StakePool> {
        if data.len() != StakePool::LEN || data[0] != POOL_TYPE {
            return None;
        }
        // Its kind, its manager, its staker, who signs deposits of stake.
        let mut b = Bytes(&data[1 + 3 * 32..]);
        let bump = b.byte()?;
        let validators = b.address()?;
        let reserve = b.address()?;
        let mint = b.address()?;
        let fee_account = b.address()?;
        let token_program = b.address()?;
        let (lamports, supply, epoch) = (b.word()?, b.word()?, b.word()?);
        // The lockup, and the fee on rewards.
        b.take(48)?;
        b.fee()?;
        b.skip_next_fee()?;
        // The validators it prefers; the fees on stake.
        b.authority()?;
        b.authority()?;
        b.fee()?;
        let stake_withdraw_fee = b.fee()?;
        b.skip_next_fee()?;
        b.byte()?;
        Some(StakePool {
            bump,
            validators,
            reserve,
            mint,
            fee_account,
            token_program,
            lamports,
            supply,
            epoch,
            deposit_authority: b.authority()?,
            deposit_fee: b.fee()?,
            referral: b.byte()?,
            withdraw_authority: b.authority()?,
            withdraw_fee: b.fee()?,
            stake_withdraw_fee,
        })
    }
}

/// **The lamports a pool has at its validators**, as its list counts them:
/// what each has at stake, and what is on its way there or back. `None`
/// for an account that is no list, or cut short.
pub fn at_stake(data: &[u8]) -> Option<u64> {
    const HEAD: usize = 9;
    const ENTRY: usize = 73;
    if data.first() != Some(&LIST_TYPE) {
        return None;
    }
    let count = data.get(5..HEAD)?.first_chunk().copied()?;
    let count = usize::try_from(u32::from_le_bytes(count)).ok()?;
    let entries = data.get(HEAD..HEAD.checked_add(count.checked_mul(ENTRY)?)?)?;
    entries
        .as_chunks::<ENTRY>()
        .0
        .iter()
        .try_fold(0u64, |sum, entry| {
            sum.checked_add(word(entry, 0)?)?
                .checked_add(word(entry, 8)?)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fields are where the bytes before them put them, with every one
    /// that can be left out there or not.
    #[test]
    fn a_pools_fields_follow_the_ones_that_are_there() {
        for there in [false, true] {
            let who = |n: u8| there.then_some(Address::new_from_array([n; 32]));
            let mut d = vec![POOL_TYPE];
            d.extend([9; 96]);
            d.push(254);
            for n in 1..=5 {
                d.extend([n; 32]);
            }
            for n in [1_000u64, 900, 77] {
                d.extend(n.to_le_bytes());
            }
            d.extend([0; 48]);
            let fee = |d: &mut Vec<u8>, numerator: u64, denominator: u64| {
                d.extend(denominator.to_le_bytes());
                d.extend(numerator.to_le_bytes());
            };
            let next = |d: &mut Vec<u8>| {
                d.push(u8::from(there));
                if there {
                    fee(d, 8, 9);
                }
            };
            let authority = |d: &mut Vec<u8>, who: Option<Address>| {
                d.push(u8::from(who.is_some()));
                d.extend(who.iter().flat_map(|who| who.to_bytes()));
            };
            fee(&mut d, 4, 100);
            next(&mut d);
            authority(&mut d, who(21));
            authority(&mut d, who(22));
            fee(&mut d, 1, 2);
            fee(&mut d, 3, 4);
            next(&mut d);
            d.push(50);
            authority(&mut d, who(23));
            fee(&mut d, 5, 10_000);
            d.push(20);
            authority(&mut d, who(24));
            fee(&mut d, 1, 1_000);
            d.resize(StakePool::LEN, 0);
            let pool = StakePool::decode(&d).unwrap();
            assert_eq!(pool.mint, Address::new_from_array([3; 32]));
            assert_eq!(pool.token_program, Address::new_from_array([5; 32]));
            assert_eq!((pool.lamports, pool.supply, pool.epoch), (1_000, 900, 77));
            assert_eq!((pool.bump, pool.referral), (254, 20));
            assert_eq!(
                (pool.deposit_authority, pool.withdraw_authority),
                (who(23), who(24))
            );
            let part = |fee: Fee| (fee.numerator, fee.denominator);
            assert_eq!(
                (part(pool.deposit_fee), part(pool.withdraw_fee)),
                ((5, 10_000), (1, 1_000))
            );
            assert_eq!(StakePool::decode(&d[..610]), None);
            d[0] = LIST_TYPE;
            assert_eq!(StakePool::decode(&d), None);
        }
    }

    /// What is at stake is the sum of the list's entries; a list cut short
    /// or of another kind is none.
    #[test]
    fn the_list_is_summed_whole_or_not_at_all() {
        let mut d = vec![LIST_TYPE, 9, 0, 0, 0, 2, 0, 0, 0];
        for (active, moving) in [(5u64, 7u64), (11, 0)] {
            d.extend(active.to_le_bytes());
            d.extend(moving.to_le_bytes());
            d.extend([0; 57]);
        }
        assert_eq!(at_stake(&d), Some(23));
        assert_eq!(at_stake(&d[..d.len() - 1]), None);
        d[0] = POOL_TYPE;
        assert_eq!(at_stake(&d), None);
        assert_eq!(at_stake(&[]), None);
    }
}
