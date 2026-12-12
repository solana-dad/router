//! **The accounts a pool's quote and leg read**, decoded from their bytes:
//! the pool itself, the program's `GlobalConfig`, and the fee program's
//! `FeeConfig` of the pools.
//!
//! The program has extended its accounts more than once, and an account is
//! brought to the current length only when somebody pays for it. So a
//! decoder reads field by field: the fields every account has are
//! required, and a field the bytes do not reach is `None`, never zero.

use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::Address;

use crate::program::{account, USDC_MINT, WRAPPED_SOL_MINT_2022};

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

/// A flag the bytes reach: `Some(Err(()))` for a byte that is neither of
/// the two a flag is written as.
fn flag_at(d: &[u8], at: usize) -> Option<Result<bool, ()>> {
    d.get(at).map(|byte| match byte {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(()),
    })
}

/// A pool's account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub index: u16,
    /// Who created the pool. A pool a coin's curve migrated into was
    /// created by that coin's
    /// [`pool_authority`](crate::program::pool_authority).
    pub creator: Address,
    pub base_mint: Address,
    pub quote_mint: Address,
    pub lp_mint: Address,
    /// The pool's two vaults.
    pub pool_base_token_account: Address,
    pub pool_quote_token_account: Address,
    pub lp_supply: u64,
    /// Who the creator share of a swap's fee goes to; the zero key on a
    /// pool with none.
    pub coin_creator: Option<Address>,
    pub is_mayhem_mode: Option<bool>,
    /// A coin that pays cashback trades with the first family of swaps.
    pub is_cashback_coin: Option<bool>,
    /// What the price adds to the quote vault's balance. Signed: below
    /// zero by the fees the vault holds until they are swept.
    pub virtual_quote_reserves: Option<i128>,
    /// The pool's own creator rate in basis points; 0 for the fee
    /// program's.
    pub creator_fee_bps: Option<u64>,
    /// The protocol and creator fees the quote vault holds until they are
    /// swept: no sale is paid out of them.
    pub protocol_fees: Option<u64>,
    pub creator_fees: Option<u64>,
}

impl PoolState {
    /// The length of every field the program has given a pool. The
    /// program brings a pool's account to it, or past it.
    pub const LEN: usize = 287;
    /// The length of the first pools: the fields every pool has.
    pub const FIRST_LEN: usize = 211;
    /// Where the account keeps its two mints: the base's, then the
    /// quote's.
    pub const BASE_MINT_AT: usize = 43;
    pub const QUOTE_MINT_AT: usize = 75;

    /// The pool from its account's bytes. `None` when they are not a
    /// pool's: another discriminator, shorter than the first pools were,
    /// or a flag that is neither set nor clear.
    pub fn decode(d: &[u8]) -> Option<PoolState> {
        if d.get(..8)? != account::POOL {
            return None;
        }
        let flag = |at: usize| flag_at(d, at).transpose().ok();
        Some(PoolState {
            index: u16::from_le_bytes(d.get(9..11)?.try_into().ok()?),
            creator: key_at(d, 11)?,
            base_mint: key_at(d, Self::BASE_MINT_AT)?,
            quote_mint: key_at(d, Self::QUOTE_MINT_AT)?,
            lp_mint: key_at(d, 107)?,
            pool_base_token_account: key_at(d, 139)?,
            pool_quote_token_account: key_at(d, 171)?,
            lp_supply: u64_at(d, 203)?,
            coin_creator: key_at(d, 211),
            is_mayhem_mode: flag(243)?,
            is_cashback_coin: flag(244)?,
            virtual_quote_reserves: d
                .get(245..261)
                .and_then(|bytes| bytes.try_into().ok())
                .map(i128::from_le_bytes),
            creator_fee_bps: u64_at(d, 261),
            // Bytes 269 and 270 are two flags of the pool's own, whether
            // its creator rate can be edited and whether it pays rewards
            // to its holders: a swap is the same whatever they say, and
            // neither is read.
            protocol_fees: u64_at(d, 271),
            creator_fees: u64_at(d, 279),
        })
    }
}

/// **The program's `GlobalConfig` account**, read in place: what a swap
/// reads of it.
#[derive(Debug, Clone, Copy)]
pub struct GlobalConfig<'a>(&'a [u8]);

impl<'a> GlobalConfig<'a> {
    const DISABLE_FLAGS_AT: usize = 56;
    const PROTOCOL_FEE_RECIPIENT_AT: usize = 57;
    const RESERVED_FEE_RECIPIENT_AT: usize = 385;
    const BUYBACK_AT: usize = 643;
    const BUYBACK_COUNT: usize = 8;
    const CREATOR_FEE_CONFIGURABLE_AT: usize = 940;
    /// The bit of the flags that switches buys off, and the one that
    /// switches sales off.
    const DISABLE_BUY: u8 = 1 << 3;
    const DISABLE_SELL: u8 = 1 << 4;

    /// `None` when the bytes are not the program's `GlobalConfig`: another
    /// discriminator, too short to say what is switched off, or a flag
    /// that is neither set nor clear.
    pub fn decode(d: &'a [u8]) -> Option<GlobalConfig<'a>> {
        if d.get(..8)? != account::GLOBAL_CONFIG {
            return None;
        }
        d.get(Self::DISABLE_FLAGS_AT)?;
        flag_at(d, Self::CREATOR_FEE_CONFIGURABLE_AT)
            .transpose()
            .ok()?;
        Some(GlobalConfig(d))
    }

    /// `true` where the program's admin has switched buys off (`buy`), or
    /// sales.
    pub fn disabled(self, buy: bool) -> bool {
        let bit = if buy {
            Self::DISABLE_BUY
        } else {
            Self::DISABLE_SELL
        };
        self.0
            .get(Self::DISABLE_FLAGS_AT)
            .is_some_and(|flags| flags & bit != 0)
    }

    /// The first of the wallets the first family of swaps may pay the
    /// protocol fee to.
    pub fn protocol_fee_recipient(self) -> Option<Address> {
        key_at(self.0, Self::PROTOCOL_FEE_RECIPIENT_AT)
    }

    /// Who the first family of swaps pays the protocol fee of a mayhem
    /// pool to.
    pub fn reserved_fee_recipient(self) -> Option<Address> {
        key_at(self.0, Self::RESERVED_FEE_RECIPIENT_AT)
    }

    /// Whether a pool's own creator rate is charged in place of the fee
    /// program's. An account from before the switch has it off.
    pub fn creator_fee_configurable(self) -> bool {
        matches!(
            flag_at(self.0, Self::CREATOR_FEE_CONFIGURABLE_AT),
            Some(Ok(true))
        )
    }

    /// The wallets a swap may name as its buyback recipient, the zero keys
    /// left out. The list is read whole or not at all.
    pub fn buyback_fee_recipients(self) -> impl Iterator<Item = Address> + 'a {
        let d = self.0;
        let whole = d.len() >= Self::BUYBACK_AT + 32 * Self::BUYBACK_COUNT;
        (0..Self::BUYBACK_COUNT)
            .filter(move |_| whole)
            .filter_map(move |i| key_at(d, Self::BUYBACK_AT + 32 * i))
            .filter(|wallet| *wallet != Address::default())
    }

    /// **The buyback recipient a swap on `pool` names.** The program takes
    /// any wallet of its list; this picks one from the pool's own address
    /// (the exclusive-or of its bytes, modulo the list), so a pool always
    /// names the same wallet and the pools spread over the list. `None`
    /// when the account lists none.
    pub fn buyback_recipient(self, pool: &Address) -> Option<Address> {
        let listed = self.buyback_fee_recipients().count();
        let fold = pool.as_ref().iter().fold(0u8, |acc, byte| acc ^ byte);
        self.buyback_fee_recipients()
            .nth(usize::from(fold).checked_rem(listed)?)
    }
}

/// The three fees of a swap, in basis points: a row of [`FeeConfig`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fees {
    pub lp: u64,
    pub protocol: u64,
    pub creator: u64,
}

impl Fees {
    /// The three together. The programs do not cap a rate, so the sum
    /// saturates instead of wrapping.
    pub const fn total(self) -> u64 {
        self.lp
            .saturating_add(self.protocol)
            .saturating_add(self.creator)
    }

    const fn is_zero(self) -> bool {
        self.lp == 0 && self.protocol == 0 && self.creator == 0
    }
}

/// Which part of the [`FeeConfig`] a pool is charged from: who created it
/// and what it is quoted in decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeClass {
    /// A pool no migration made: one row, whatever its quote.
    Flat,
    /// A migrated pool quoted in SOL: the tiers by market cap in lamports.
    Sol,
    /// A migrated pool quoted in USDC: the tiers by market cap in USDC
    /// atoms.
    Stable,
    /// A migrated pool in any other quote: one row.
    Other,
}

impl FeeClass {
    /// The class of a pool quoted in `quote_mint`, `canonical` where a
    /// coin's migration made it. `None` for a migrated pool quoted in the
    /// Token-2022 wrapped SOL: the fee program counts that as SOL, and
    /// this module has seen no such pool charged.
    pub fn of(canonical: bool, quote_mint: &Address) -> Option<FeeClass> {
        Some(if !canonical {
            FeeClass::Flat
        } else if *quote_mint == WRAPPED_SOL_MINT {
            FeeClass::Sol
        } else if *quote_mint == USDC_MINT {
            FeeClass::Stable
        } else if *quote_mint == WRAPPED_SOL_MINT_2022 {
            return None;
        } else {
            FeeClass::Other
        })
    }

    /// `true` where the row depends on the pool's market cap.
    pub const fn tiered(self) -> bool {
        matches!(self, FeeClass::Sol | FeeClass::Stable)
    }
}

/// **The fee program's `FeeConfig`**, read in place.
///
/// ```text
/// discriminator 8 | bump 1 | admin 32 | flat fees 3 × u64 |
/// tiers: count u32, then (threshold u128, 3 × u64) each |
/// stable tiers: the same | other-quote fees 3 × u64
/// ```
///
/// Each row is `(lp, protocol, creator)` in basis points.
#[derive(Debug, Clone, Copy)]
pub struct FeeConfig<'a>(&'a [u8]);

const FLAT_AT: usize = 41;
const TIERS_AT: usize = 65;
const TIER_LEN: usize = 16 + 24;

impl<'a> FeeConfig<'a> {
    /// `None` unless the bytes are a `FeeConfig` that reaches the end of
    /// its first table.
    pub fn decode(d: &'a [u8]) -> Option<FeeConfig<'a>> {
        if d.get(..8)? != account::FEE_CONFIG {
            return None;
        }
        let config = FeeConfig(d);
        config.table(TIERS_AT)?;
        Some(config)
    }

    fn fees_at(self, at: usize) -> Option<Fees> {
        Some(Fees {
            lp: u64_at(self.0, at)?,
            protocol: u64_at(self.0, at.checked_add(8)?)?,
            creator: u64_at(self.0, at.checked_add(16)?)?,
        })
    }

    /// `(first row, rows, end)` of the table whose count is at `at`, if the
    /// bytes hold all of it.
    fn table(self, at: usize) -> Option<(usize, usize, usize)> {
        let count = self.0.get(at..at.checked_add(4)?)?;
        let rows = usize::try_from(u32::from_le_bytes(count.try_into().ok()?)).ok()?;
        let start = at.checked_add(4)?;
        let end = start.checked_add(rows.checked_mul(TIER_LEN)?)?;
        (end <= self.0.len()).then_some((start, rows, end))
    }

    /// Where the table of the stable quotes starts: after the first.
    fn stable_at(self) -> Option<usize> {
        self.table(TIERS_AT).map(|(_, _, end)| end)
    }

    /// **The row of a market cap**, as the fee program picks it: the last
    /// row, in the table's own order, whose threshold the market cap
    /// reaches; the first row where it reaches none. `None` on a table
    /// with no row.
    fn tier(self, at: usize, market_cap: u128) -> Option<Fees> {
        self.tier_at(at, market_cap).map(|(_, fees)| fees)
    }

    /// The tier of `market_cap` in the table at `at`, and its row: the
    /// last whose threshold is at most it, or the first.
    fn tier_at(self, at: usize, market_cap: u128) -> Option<(usize, Fees)> {
        let (start, rows, _) = self.table(at)?;
        let row = |i: usize| -> Option<(u128, Fees)> {
            let at = start.checked_add(i.checked_mul(TIER_LEN)?)?;
            let threshold = self.0.get(at..at.checked_add(16)?)?;
            Some((
                u128::from_le_bytes(threshold.try_into().ok()?),
                self.fees_at(at.checked_add(16)?)?,
            ))
        };
        let (_, first) = (rows > 0).then(|| row(0)).flatten()?;
        for i in (0..rows).rev() {
            let (threshold, fees) = row(i)?;
            if market_cap >= threshold {
                return Some((i, fees));
            }
        }
        Some((0, first))
    }

    /// **The row of every market cap at most `market_cap`**, where they
    /// are one tier's: a pool whose market cap is known only to be at most
    /// that is charged it. `None` where a tier starts on the way, or
    /// where the bytes hold no row for the class.
    pub fn row_up_to(self, class: FeeClass, market_cap: u128) -> Option<Fees> {
        let at = match class {
            FeeClass::Sol => TIERS_AT,
            FeeClass::Stable => self.stable_at()?,
            FeeClass::Flat | FeeClass::Other => return self.row(class, market_cap),
        };
        let (lowest, _) = self.tier_at(at, 0)?;
        let (index, fees) = self.tier_at(at, market_cap)?;
        (index == lowest).then_some(fees)
    }

    /// The row of every pool no migration made.
    pub fn flat(self) -> Option<Fees> {
        self.fees_at(FLAT_AT)
    }

    /// The row of a migrated pool quoted in neither SOL nor USDC, as it is
    /// written.
    pub fn other_quote(self) -> Option<Fees> {
        let (_, _, end) = self.table(self.stable_at()?)?;
        self.fees_at(end)
    }

    /// **The row a pool of `class` is charged at `market_cap`**, which is
    /// read only where the class is tiered. A row of the other quotes that
    /// is all zeros was never set: the fee program charges such a pool the
    /// flat row. `None` where the bytes hold no row for the class.
    pub fn row(self, class: FeeClass, market_cap: u128) -> Option<Fees> {
        match class {
            FeeClass::Flat => self.flat(),
            FeeClass::Sol => self.tier(TIERS_AT, market_cap),
            FeeClass::Stable => self.tier(self.stable_at()?, market_cap),
            FeeClass::Other => match self.other_quote()? {
                unset if unset.is_zero() => self.flat(),
                row => Some(row),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The accounts as mainnet held them (`tests/data/README.md`).
    const GLOBAL_CONFIG: &[u8] = include_bytes!("../tests/data/global-config.bin");
    const FEE_CONFIG: &[u8] = include_bytes!("../tests/data/fee-config.bin");
    const POOL: &[u8] = include_bytes!("../tests/data/pool-token-quoted.bin");

    fn key(s: &str) -> Address {
        s.parse().unwrap()
    }

    /// A migrated pool quoted in a token, with a creator rate of its own,
    /// a virtual reserve and fees waiting in its vault, as the chain held
    /// it.
    #[test]
    fn a_pool_reads_as_the_chain_wrote_it() {
        assert_eq!(POOL.len(), 301);
        let p = PoolState::decode(POOL).unwrap();
        assert_eq!(p.index, 0);
        assert_eq!(
            p.creator,
            key("HJg3kPiZjo6LD8aqKMYrV5kSaft7khkEkxpADpoYZzp1")
        );
        assert_eq!(
            p.base_mint,
            key("Hg5Ja55T5wESq4vyFoiVCMeHXtGyVA69X2UHq8hgpump")
        );
        assert_eq!(
            p.quote_mint,
            key("pumpCmXqMfrsAkQ5r49WcJnRayYRqmXz6ae8H7H9Dfn")
        );
        assert_eq!(
            p.coin_creator,
            Some(key("CZqfz7EdR1bBz8Av6psui1P7Rq7tEQ6Wjos8NJMHCSdr"))
        );
        assert_eq!(p.is_mayhem_mode, Some(false));
        assert_eq!(p.is_cashback_coin, Some(false));
        assert_eq!(p.creator_fee_bps, Some(100));
        let (virtual_quote, protocol_fees, creator_fees) = POOL_NUMBERS;
        assert_eq!(p.virtual_quote_reserves, Some(virtual_quote));
        assert_eq!(p.protocol_fees, Some(protocol_fees));
        assert_eq!(p.creator_fees, Some(creator_fees));
        // The vaults are the pool's associated token accounts of its two
        // mints, both under Token-2022.
        let ata = |mint: &Address| {
            dad_token::pda::ata(&POOL_KEY, &dad_token::address::TOKEN_2022_PROGRAM, mint)
        };
        assert_eq!(Some(p.pool_base_token_account), ata(&p.base_mint));
        assert_eq!(Some(p.pool_quote_token_account), ata(&p.quote_mint));
        assert_ne!(p.pool_base_token_account, p.pool_quote_token_account);
        assert_ne!(p.lp_mint, p.base_mint);
    }

    /// The pool the bytes of [`POOL`] are of, and the numbers that move
    /// with every swap as they were when it was recorded.
    const POOL_KEY: Address =
        Address::from_str_const("Cb7ZRgPLhji3Th7htXyKEqbXvNjPpeTvckXuWakBUhXu");
    const POOL_NUMBERS: (i128, u64, u64) = (585_198_130_556, 2_453_790, 23_201_759);

    /// A pool of the first layout, 211 bytes: its fields are read, and
    /// every later one is absent, not zero. One byte less is not a pool.
    #[test]
    fn an_account_that_predates_a_field_does_not_have_it() {
        let old = PoolState::decode(&POOL[..PoolState::FIRST_LEN]).unwrap();
        assert_eq!(old.creator, PoolState::decode(POOL).unwrap().creator);
        assert_eq!(old.coin_creator, None);
        assert_eq!(old.is_mayhem_mode, None);
        assert_eq!(old.is_cashback_coin, None);
        assert_eq!(old.virtual_quote_reserves, None);
        assert_eq!(old.creator_fee_bps, None);
        assert_eq!((old.protocol_fees, old.creator_fees), (None, None));
        assert_eq!(PoolState::decode(&POOL[..PoolState::FIRST_LEN - 1]), None);
        assert_eq!(PoolState::FIRST_LEN, 211);
        // Each later field appears with its last byte, not before.
        type Has = (bool, bool, bool, bool, bool, bool, bool);
        let has = |len: usize| -> Has {
            let p = PoolState::decode(&POOL[..len]).unwrap();
            (
                p.coin_creator.is_some(),
                p.is_mayhem_mode.is_some(),
                p.is_cashback_coin.is_some(),
                p.virtual_quote_reserves.is_some(),
                p.creator_fee_bps.is_some(),
                p.protocol_fees.is_some(),
                p.creator_fees.is_some(),
            )
        };
        let (t, f) = (true, false);
        for (len, expected) in [
            (242, (f, f, f, f, f, f, f)),
            (243, (t, f, f, f, f, f, f)),
            (244, (t, t, f, f, f, f, f)),
            (245, (t, t, t, f, f, f, f)),
            (260, (t, t, t, f, f, f, f)),
            (261, (t, t, t, t, f, f, f)),
            (268, (t, t, t, t, f, f, f)),
            (269, (t, t, t, t, t, f, f)),
            (278, (t, t, t, t, t, f, f)),
            (279, (t, t, t, t, t, t, f)),
            (286, (t, t, t, t, t, t, f)),
            (287, (t, t, t, t, t, t, t)),
        ] {
            assert_eq!(has(len), expected, "{len}");
        }
        assert_eq!(PoolState::LEN, 287);
        // Another account of the program is not a pool, and no bytes are.
        assert_eq!(PoolState::decode(GLOBAL_CONFIG), None);
        assert_eq!(PoolState::decode(&[]), None);
    }

    /// Every field is read from its own place: a pool written by hand,
    /// each field another value.
    #[test]
    fn every_field_of_a_pool_is_its_own() {
        let mut d = vec![0u8; PoolState::LEN];
        d[..8].copy_from_slice(&account::POOL);
        d[8] = 254;
        d[9..11].copy_from_slice(&0x0302u16.to_le_bytes());
        for (i, at) in [11usize, 43, 75, 107, 139, 171, 211]
            .into_iter()
            .enumerate()
        {
            d[at..at + 32].fill(10 + i as u8);
        }
        d[203..211].copy_from_slice(&0x1111_2222_3333_4444u64.to_le_bytes());
        d[243] = 1;
        d[244] = 0;
        d[245..261]
            .copy_from_slice(&(-0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10i128).to_le_bytes());
        d[261..269].copy_from_slice(&250u64.to_le_bytes());
        d[269] = 1;
        d[270] = 1;
        d[271..279].copy_from_slice(&0x5555u64.to_le_bytes());
        d[279..287].copy_from_slice(&0x6666u64.to_le_bytes());
        let k = |n: u8| Address::new_from_array([n; 32]);
        assert_eq!(
            PoolState::decode(&d),
            Some(PoolState {
                index: 0x0302,
                creator: k(10),
                base_mint: k(11),
                quote_mint: k(12),
                lp_mint: k(13),
                pool_base_token_account: k(14),
                pool_quote_token_account: k(15),
                lp_supply: 0x1111_2222_3333_4444,
                coin_creator: Some(k(16)),
                is_mayhem_mode: Some(true),
                is_cashback_coin: Some(false),
                virtual_quote_reserves: Some(-0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10),
                creator_fee_bps: Some(250),
                protocol_fees: Some(0x5555),
                creator_fees: Some(0x6666),
            })
        );
        // The two flags the other way round.
        d[243] = 0;
        d[244] = 1;
        let p = PoolState::decode(&d).unwrap();
        assert_eq!(
            (p.is_mayhem_mode, p.is_cashback_coin),
            (Some(false), Some(true))
        );
        // A flag is set or clear: any other byte is not one the program
        // wrote, and the account is not read as a pool.
        for at in [243, 244] {
            let mut odd = d.clone();
            odd[at] = 2;
            assert_eq!(PoolState::decode(&odd), None, "{at}");
        }
        let mut other = d.clone();
        other[0] ^= 1;
        assert_eq!(PoolState::decode(&other), None);
    }

    #[test]
    fn the_global_config_reads_as_the_chain_wrote_it() {
        assert_eq!(GLOBAL_CONFIG.len(), 949);
        let g = GlobalConfig::decode(GLOBAL_CONFIG).unwrap();
        assert!(!g.disabled(true) && !g.disabled(false));
        assert_eq!(
            g.protocol_fee_recipient(),
            Some(key("62qc2CNXwrYqQScmEdiZFFAnJR262PxWEuNQtxfafNgV"))
        );
        assert_eq!(
            g.reserved_fee_recipient(),
            Some(key("GesfTA3X2arioaHp8bbKdjG9vJtskViWACZoYvxp4twS"))
        );
        let list: Vec<Address> = g.buyback_fee_recipients().collect();
        assert_eq!(list.len(), 8);
        assert_eq!(
            list.first(),
            Some(&key("5YxQFdt3Tr9zJLvkFccqXVUwhdTWJQc1fFg2YPbxvxeD"))
        );
        assert_eq!(
            list.last(),
            Some(&key("A7hAgCzFw14fejgCp387JUJRMNyz4j89JKnhtKU8piqW"))
        );
        assert!(g.creator_fee_configurable());
        assert!(GlobalConfig::decode(POOL).is_none());
        assert!(GlobalConfig::decode(&[]).is_none());
        // An account that ends before a field does not have it; one that
        // ends inside the buyback list has no list: never a part of it.
        let g = GlobalConfig::decode(&GLOBAL_CONFIG[..57]).unwrap();
        assert_eq!(g.protocol_fee_recipient(), None);
        assert_eq!(g.reserved_fee_recipient(), None);
        assert_eq!(g.buyback_fee_recipients().count(), 0);
        assert!(!g.creator_fee_configurable());
        assert!(GlobalConfig::decode(&GLOBAL_CONFIG[..56]).is_none());
        for len in [643, 643 + 32 * 8 - 1] {
            let g = GlobalConfig::decode(&GLOBAL_CONFIG[..len]).unwrap();
            assert_eq!(g.buyback_fee_recipients().count(), 0, "{len}");
            assert!(g.reserved_fee_recipient().is_some());
        }
        let g = GlobalConfig::decode(&GLOBAL_CONFIG[..643 + 32 * 8]).unwrap();
        assert_eq!(g.buyback_fee_recipients().count(), 8);
        assert!(!g.creator_fee_configurable());
        assert!(GlobalConfig::decode(&GLOBAL_CONFIG[..941])
            .unwrap()
            .creator_fee_configurable());
        // The switch written off, and a byte that is no flag.
        let mut off = GLOBAL_CONFIG.to_vec();
        off[940] = 0;
        assert!(!GlobalConfig::decode(&off)
            .unwrap()
            .creator_fee_configurable());
        off[940] = 7;
        assert!(GlobalConfig::decode(&off).is_none());
    }

    /// Buys and sales are switched off by their own bits, and by no other.
    #[test]
    fn each_side_is_switched_off_by_its_own_bit() {
        let with = |flags: u8| {
            let mut d = GLOBAL_CONFIG.to_vec();
            d[56] = flags;
            d
        };
        let off = |flags: u8, buy: bool| GlobalConfig::decode(&with(flags)).unwrap().disabled(buy);
        assert!(off(0b0_1000, true));
        assert!(!off(0b0_1000, false));
        assert!(off(0b1_0000, false));
        assert!(!off(0b1_0000, true));
        // Creating pools, deposits and withdrawals are not swaps.
        assert!(!off(0b0_0111, true) && !off(0b0_0111, false));
        assert!(off(0xff, true) && off(0xff, false));
    }

    /// The pick is the exclusive-or of the pool's bytes modulo the list. A
    /// pool of 32 equal bytes folds to zero and names the first wallet;
    /// one byte set to 5 names the sixth.
    #[test]
    fn a_pool_always_names_the_same_buyback_wallet() {
        let g = GlobalConfig::decode(GLOBAL_CONFIG).unwrap();
        let list: Vec<Address> = g.buyback_fee_recipients().collect();
        assert_eq!(
            g.buyback_recipient(&Address::new_from_array([7; 32])),
            Some(list[0])
        );
        let mut one = [0u8; 32];
        one[9] = 5;
        assert_eq!(
            g.buyback_recipient(&Address::new_from_array(one)),
            Some(list[5])
        );
        one[9] = 13;
        assert_eq!(
            g.buyback_recipient(&Address::new_from_array(one)),
            Some(list[13 % 8])
        );
        // It is an exclusive-or and not a sum: two equal bytes cancel, and
        // 6 with 3 is 5.
        let mut two = [0u8; 32];
        (two[9], two[20]) = (5, 5);
        assert_eq!(
            g.buyback_recipient(&Address::new_from_array(two)),
            Some(list[0])
        );
        (two[9], two[20]) = (6, 3);
        assert_eq!(
            g.buyback_recipient(&Address::new_from_array(two)),
            Some(list[5])
        );
        // A list with a zero key in it is shorter, and the pick follows.
        let mut fewer = GLOBAL_CONFIG.to_vec();
        fewer[643..643 + 32].fill(0);
        let g = GlobalConfig::decode(&fewer).unwrap();
        assert_eq!(g.buyback_fee_recipients().count(), 7);
        assert_eq!(
            g.buyback_recipient(&Address::new_from_array([7; 32])),
            Some(list[1])
        );
        one[9] = 6;
        assert_eq!(
            g.buyback_recipient(&Address::new_from_array(one)),
            Some(list[7])
        );
        // No list, no pick: never a wallet from somewhere else.
        let none = GlobalConfig::decode(&GLOBAL_CONFIG[..643]).unwrap();
        assert_eq!(
            none.buyback_recipient(&Address::new_from_array([7; 32])),
            None
        );
    }

    const fn fees(lp: u64, protocol: u64, creator: u64) -> Fees {
        Fees {
            lp,
            protocol,
            creator,
        }
    }

    /// Mainnet's config of the pools: a flat row, twenty-five tiers by
    /// market cap for each of SOL and USDC, and a row for every other
    /// quote.
    #[test]
    fn the_fee_config_reads_as_the_chain_wrote_it() {
        assert_eq!(FEE_CONFIG.len(), 4_097);
        let c = FeeConfig::decode(FEE_CONFIG).unwrap();
        assert_eq!(c.flat(), Some(fees(25, 5, 0)));
        assert_eq!(c.other_quote(), Some(fees(20, 5, 5)));
        assert_eq!(c.table(TIERS_AT).map(|(_, rows, _)| rows), Some(25));
        assert_eq!(
            c.table(c.stable_at().unwrap()).map(|(_, rows, _)| rows),
            Some(25)
        );
        let sol = |market_cap: u128| c.row(FeeClass::Sol, market_cap).unwrap();
        let stable = |market_cap: u128| c.row(FeeClass::Stable, market_cap).unwrap();
        // Below 420 SOL, at it to the lamport, and at the last threshold.
        assert_eq!(sol(0), fees(2, 93, 30));
        assert_eq!(sol(419_999_999_999), fees(2, 93, 30));
        assert_eq!(sol(420_000_000_000), fees(20, 5, 95));
        assert_eq!(sol(1_469_999_999_999), fees(20, 5, 95));
        assert_eq!(sol(1_470_000_000_000), fees(20, 5, 90));
        assert_eq!(sol(98_239_999_999_999), fees(20, 5, 8));
        assert_eq!(sol(98_240_000_000_000), fees(20, 5, 5));
        assert_eq!(sol(u128::MAX), fees(20, 5, 5));
        // The same market cap in USDC atoms is another row: 59,000 USDC is
        // the first threshold there.
        assert_eq!(stable(58_999_999_999), fees(2, 93, 30));
        assert_eq!(stable(59_000_000_000), fees(20, 5, 95));
        assert_eq!(stable(420_000_000_000), fees(20, 5, 90));
        assert_eq!(stable(20_000_000_000_000), fees(20, 5, 5));
        // The classes without tiers do not read the market cap.
        for market_cap in [0, u128::MAX] {
            assert_eq!(c.row(FeeClass::Flat, market_cap), Some(fees(25, 5, 0)));
            assert_eq!(c.row(FeeClass::Other, market_cap), Some(fees(20, 5, 5)));
        }
        assert!(FeeConfig::decode(GLOBAL_CONFIG).is_none());
        assert!(FeeConfig::decode(&[]).is_none());
    }

    fn config(flat: Fees, sol: &[(u128, Fees)], stable: &[(u128, Fees)], other: Fees) -> Vec<u8> {
        fn row(out: &mut Vec<u8>, fees: Fees) {
            for x in [fees.lp, fees.protocol, fees.creator] {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
        let mut d = account::FEE_CONFIG.to_vec();
        d.push(255);
        d.extend_from_slice(&[9; 32]);
        row(&mut d, flat);
        for table in [sol, stable] {
            d.extend_from_slice(&(table.len() as u32).to_le_bytes());
            for (threshold, fees) in table {
                d.extend_from_slice(&threshold.to_le_bytes());
                row(&mut d, *fees);
            }
        }
        row(&mut d, other);
        d
    }

    /// A config written by hand, each part with its own rows: a class
    /// reads its own part and no other.
    #[test]
    fn each_class_reads_its_own_part() {
        let d = config(
            fees(1, 2, 3),
            &[(0, fees(4, 5, 6)), (1_000, fees(7, 8, 9))],
            &[(0, fees(10, 11, 12)), (500, fees(13, 14, 15))],
            fees(16, 17, 18),
        );
        let c = FeeConfig::decode(&d).unwrap();
        assert_eq!(c.row(FeeClass::Flat, 999), Some(fees(1, 2, 3)));
        assert_eq!(c.row(FeeClass::Sol, 999), Some(fees(4, 5, 6)));
        assert_eq!(c.row(FeeClass::Sol, 1_000), Some(fees(7, 8, 9)));
        assert_eq!(c.row(FeeClass::Stable, 499), Some(fees(10, 11, 12)));
        assert_eq!(c.row(FeeClass::Stable, 500), Some(fees(13, 14, 15)));
        assert_eq!(c.row(FeeClass::Stable, 999), Some(fees(13, 14, 15)));
        assert_eq!(c.row(FeeClass::Other, 999), Some(fees(16, 17, 18)));
    }

    /// The fee program's own pick: the last row, in the table's order,
    /// whose threshold the market cap reaches, and the first row below
    /// every threshold. On a table that is not sorted that is not the row
    /// with the highest threshold reached.
    #[test]
    fn a_tier_is_picked_as_the_fee_program_picks_it() {
        let rows = [
            (100u128, fees(1, 0, 0)),
            (300, fees(2, 0, 0)),
            (200, fees(3, 0, 0)),
        ];
        let d = config(fees(9, 9, 9), &rows, &[], fees(9, 9, 9));
        let c = FeeConfig::decode(&d).unwrap();
        let lp = |market_cap: u128| c.row(FeeClass::Sol, market_cap).unwrap().lp;
        // Below the first row's threshold: the first row.
        assert_eq!(lp(0), 1);
        assert_eq!(lp(99), 1);
        assert_eq!(lp(100), 1);
        assert_eq!(lp(199), 1);
        // The last row reached, not the highest threshold reached.
        assert_eq!(lp(200), 3);
        assert_eq!(lp(300), 3);
        assert_eq!(lp(u128::MAX), 3);
        // A first row that starts above the market cap is still the row.
        let d = config(fees(9, 9, 9), &[(500, fees(4, 0, 0))], &[], fees(9, 9, 9));
        let c = FeeConfig::decode(&d).unwrap();
        assert_eq!(c.row(FeeClass::Sol, 0).map(|f| f.lp), Some(4));
        assert_eq!(c.row(FeeClass::Sol, 500).map(|f| f.lp), Some(4));
        // A table with no row has none, and no other table stands in.
        assert_eq!(c.row(FeeClass::Stable, 0), None);
        // Nor do the bytes after its count, which would read as a row: a
        // table emptied by writing its count alone.
        let mut emptied = config(
            fees(9, 9, 9),
            &[(0, fees(4, 0, 0))],
            &[(0, fees(5, 0, 0))],
            fees(9, 9, 9),
        );
        assert_eq!(
            FeeConfig::decode(&emptied)
                .unwrap()
                .row(FeeClass::Stable, 7)
                .map(|f| f.lp),
            Some(5)
        );
        let stable_at = TIERS_AT + 4 + TIER_LEN;
        emptied[stable_at..stable_at + 4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(
            FeeConfig::decode(&emptied)
                .unwrap()
                .row(FeeClass::Stable, 7),
            None
        );
        let d = config(fees(9, 9, 9), &[], &[(0, fees(5, 0, 0))], fees(9, 9, 9));
        let c = FeeConfig::decode(&d).unwrap();
        assert_eq!(c.row(FeeClass::Sol, 0), None);
        assert_eq!(c.row(FeeClass::Stable, 0).map(|f| f.lp), Some(5));
    }

    /// A row of the other quotes that is all zeros was never set: such a
    /// pool is charged the flat row. A row with one rate set is a row.
    #[test]
    fn an_unset_row_of_the_other_quotes_is_the_flat_row() {
        let table = [(0u128, fees(4, 5, 6))];
        let d = config(fees(1, 2, 3), &table, &table, fees(0, 0, 0));
        let c = FeeConfig::decode(&d).unwrap();
        assert_eq!(c.other_quote(), Some(fees(0, 0, 0)));
        assert_eq!(c.row(FeeClass::Other, 0), Some(fees(1, 2, 3)));
        for set in [fees(1, 0, 0), fees(0, 1, 0), fees(0, 0, 1)] {
            let d = config(fees(1, 2, 3), &table, &table, set);
            let c = FeeConfig::decode(&d).unwrap();
            assert_eq!(c.row(FeeClass::Other, 0), Some(set), "{set:?}");
        }
    }

    /// Bytes that end inside a part have no row there, and none is made
    /// up from what is before it.
    #[test]
    fn a_config_cut_short_has_no_row_past_its_end() {
        let whole = config(
            fees(1, 2, 3),
            &[(0, fees(4, 5, 6))],
            &[(0, fees(7, 8, 9))],
            fees(10, 11, 12),
        );
        // Inside the first table: no config.
        assert!(FeeConfig::decode(&whole[..TIERS_AT + 4 + TIER_LEN - 1]).is_none());
        assert!(FeeConfig::decode(&whole[..TIERS_AT + 3]).is_none());
        // After it: the first table, and nothing of the second.
        let c = FeeConfig::decode(&whole[..TIERS_AT + 4 + TIER_LEN]).unwrap();
        assert_eq!(c.row(FeeClass::Sol, 0), Some(fees(4, 5, 6)));
        assert_eq!(c.row(FeeClass::Stable, 0), None);
        assert_eq!(c.row(FeeClass::Other, 0), None);
        assert_eq!(c.row(FeeClass::Flat, 0), Some(fees(1, 2, 3)));
        // One byte short of the last row.
        let c = FeeConfig::decode(&whole[..whole.len() - 1]).unwrap();
        assert_eq!(c.row(FeeClass::Stable, 0), Some(fees(7, 8, 9)));
        assert_eq!(c.row(FeeClass::Other, 0), None);
        // A count that would run past any account is not followed.
        let mut huge = whole.clone();
        huge[TIERS_AT..TIERS_AT + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(FeeConfig::decode(&huge).is_none());
        let stable_at = TIERS_AT + 4 + TIER_LEN;
        let mut huge = whole.clone();
        huge[stable_at..stable_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let c = FeeConfig::decode(&huge).unwrap();
        assert_eq!(c.row(FeeClass::Stable, 0), None);
        assert_eq!(c.row(FeeClass::Other, 0), None);
    }

    #[test]
    fn a_pool_is_charged_by_who_made_it_and_by_its_quote() {
        let other = Address::new_from_array([9; 32]);
        assert_eq!(FeeClass::of(true, &WRAPPED_SOL_MINT), Some(FeeClass::Sol));
        assert_eq!(FeeClass::of(true, &USDC_MINT), Some(FeeClass::Stable));
        assert_eq!(FeeClass::of(true, &other), Some(FeeClass::Other));
        assert_eq!(FeeClass::of(true, &WRAPPED_SOL_MINT_2022), None);
        for quote in [WRAPPED_SOL_MINT, USDC_MINT, other, WRAPPED_SOL_MINT_2022] {
            assert_eq!(FeeClass::of(false, &quote), Some(FeeClass::Flat));
        }
        assert!(FeeClass::Sol.tiered() && FeeClass::Stable.tiered());
        assert!(!FeeClass::Flat.tiered() && !FeeClass::Other.tiered());
    }

    /// The market cap is read only where the class is tiered: the row of
    /// any other class is the same at every market cap.
    #[test]
    fn a_row_that_is_not_tiered_is_the_same_at_every_market_cap() {
        let config = FeeConfig::decode(FEE_CONFIG).unwrap();
        for class in [FeeClass::Flat, FeeClass::Other] {
            assert!(!class.tiered());
            let row = config.row(class, 0);
            assert!(row.is_some());
            for market_cap in [1, 420_000_000_000, u128::MAX] {
                assert_eq!(config.row(class, market_cap), row, "{class:?}");
            }
        }
        for class in [FeeClass::Sol, FeeClass::Stable] {
            assert!(class.tiered());
            assert_ne!(config.row(class, 0), config.row(class, u128::MAX));
        }
    }

    #[test]
    fn a_total_saturates() {
        assert_eq!(fees(u64::MAX, 1, 1).total(), u64::MAX);
        assert_eq!(fees(2, 93, 30).total(), 125);
        assert!(fees(0, 0, 0).is_zero());
        for one in [fees(1, 0, 0), fees(0, 1, 0), fees(0, 0, 1)] {
            assert!(!one.is_zero());
        }
    }
}
