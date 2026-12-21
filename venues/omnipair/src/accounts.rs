//! **The accounts a swap reads**: the pair, its rate model and the
//! program's shares.

use dad_venue::Address;

use crate::program::account;

/// One token of a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub mint: Address,
    /// What the pair is priced on: its cash and what its borrowers owe.
    pub reserve: u64,
    /// What of the reserve is there to be paid out.
    pub cash: u64,
    /// What borrowers owed at the pair's last update.
    pub debt: u64,
    /// The yearly rate they owed it at, in parts of 10⁹.
    pub rate: u64,
    /// The bump of the reserve's vault.
    pub vault_bump: u8,
}

/// A pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairState {
    pub token_0: Token,
    pub token_1: Token,
    pub rate_model: Address,
    /// The fee on a swap's input, in basis points.
    pub swap_fee_bps: u16,
    /// The slot its interest was last added at.
    pub last_update: u64,
}

/// Bytes read one field after the other: a pair keeps an optional field
/// among its first, whose absence moves every one after it.
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (taken, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*taken)
    }

    fn key(&mut self) -> Option<Address> {
        self.take().map(Address::new_from_array)
    }

    fn word(&mut self) -> Option<u64> {
        self.take().map(u64::from_le_bytes)
    }

    fn half(&mut self) -> Option<u16> {
        self.take().map(u16::from_le_bytes)
    }
}

impl PairState {
    pub const LEN: usize = 350;
    pub const MINT_0_AT: usize = 8;
    pub const MINT_1_AT: usize = 40;

    /// The pair in `data`: `None` for bytes that are not one.
    pub fn decode(data: &[u8]) -> Option<PairState> {
        if data.len() != Self::LEN {
            return None;
        }
        let mut at = Fields(data.strip_prefix(&account::PAIR)?);
        let (mint_0, mint_1) = (at.key()?, at.key()?);
        let _lp_mint = at.key()?;
        let rate_model = at.key()?;
        let swap_fee_bps = at.half()?;
        let _price_half_life = at.word()?;
        match at.take()? {
            [0] => {}
            [1] => {
                let _collateral_factor = at.half()?;
            }
            _ => return None,
        }
        let (reserve_0, reserve_1) = (at.word()?, at.word()?);
        let (cash_0, cash_1) = (at.word()?, at.word()?);
        let _average_prices: [u8; 32] = at.take()?;
        let last_update = at.word()?;
        let (rate_0, rate_1) = (at.word()?, at.word()?);
        let (debt_0, debt_1) = (at.word()?, at.word()?);
        // The shares of the two debts, the supply, the two collaterals, the
        // decimals, the hash of the parameters, the version and the bump.
        let _rest: [u8; 92] = at.take()?;
        let [bump_0, bump_1] = at.take()?;
        Some(PairState {
            token_0: Token {
                mint: mint_0,
                reserve: reserve_0,
                cash: cash_0,
                debt: debt_0,
                rate: rate_0,
                vault_bump: bump_0,
            },
            token_1: Token {
                mint: mint_1,
                reserve: reserve_1,
                cash: cash_1,
                debt: debt_1,
                rate: rate_1,
                vault_bump: bump_1,
            },
            rate_model,
            swap_fee_bps,
            last_update,
        })
    }
}

/// How the rate of a debt moves with how much of a reserve is lent. Every
/// rate and every bound is in parts of 10⁹.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateModel {
    /// What the rate grows or falls by in a millisecond, of itself.
    pub speed: u64,
    /// The share lent under which the rate falls.
    pub falls_under: u64,
    /// The share lent over which it grows.
    pub grows_over: u64,
    pub least: u64,
    /// None where it is zero.
    pub most: u64,
}

impl RateModel {
    pub const LEN: usize = 64;

    /// The model in `data`: `None` for bytes that are not one.
    pub fn decode(data: &[u8]) -> Option<RateModel> {
        if data.len() != Self::LEN {
            return None;
        }
        let mut at = Fields(data.strip_prefix(&account::RATE_MODEL)?);
        let (speed, falls_under, grows_over) = (at.word()?, at.word()?, at.word()?);
        let _half_life = at.word()?;
        Some(RateModel {
            speed,
            falls_under,
            grows_over,
            least: at.word()?,
            most: at.word()?,
        })
    }
}

/// What the program keeps, in basis points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shares {
    /// Of a swap's fee.
    pub swap_bps: u16,
    /// On top of the interest borrowers owe a pair.
    pub interest_bps: u16,
}

impl Shares {
    const SWAP_AT: usize = 137;
    const INTEREST_AT: usize = 139;
    /// The authority's account.
    pub const LEN: usize = 149;

    /// The shares in the authority's account: `None` for bytes that are
    /// not it.
    pub fn decode(data: &[u8]) -> Option<Shares> {
        if data.len() != Self::LEN || !data.starts_with(&account::FUTARCHY_AUTHORITY) {
            return None;
        }
        let half = |at: usize| -> Option<u16> {
            Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
        };
        Some(Shares {
            swap_bps: half(Self::SWAP_AT)?,
            interest_bps: half(Self::INTEREST_AT)?,
        })
    }
}
