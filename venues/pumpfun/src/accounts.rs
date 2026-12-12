//! **The accounts a curve's quote and leg read**, decoded from their bytes:
//! the curve itself, the program's `Global`, and the fee program's
//! `FeeConfig`.
//!
//! The program has extended its accounts more than once, and an account is
//! brought to the current length only at its next trade. So a decoder reads
//! field by field: the fields every account has are required, and a field
//! the bytes do not reach is `None`, never zero. So is a field the program
//! does not read yet: it reads a curve's own creator rate a byte after the
//! rate's last, and the two fees a curve holds together, with the last
//! byte of the second.
//!
//! The fields of the creation-slot tax are the exception: the program
//! reads them as zero and the zero key where the account is shorter, and
//! so does a decoder. A curve's slot of creation and its exempt creator
//! are read from an account of today's length, 206 bytes; a curve shorter
//! than that was created before them, and never pays the tax. The tax's
//! rate is read from a `Global` of 1,104 bytes; a shorter one has none.

use dad_venue::Address;

use crate::program::{account, USDC_MINT};
use dad_token::address::WRAPPED_SOL_MINT;

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

fn key_at(d: &[u8], at: usize) -> Option<Address> {
    Address::try_from(d.get(at..at.checked_add(32)?)?).ok()
}

fn flag_at(d: &[u8], at: usize) -> Option<bool> {
    d.get(at).map(|b| *b != 0)
}

/// A curve's account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BondingCurve {
    /// The reserves the price is computed on.
    pub virtual_token_reserves: u64,
    /// In lamports on a curve quoted in SOL, in the quote mint's atoms on
    /// one quoted in a token.
    pub virtual_quote_reserves: u64,
    /// The tokens the curve still has to sell.
    pub real_token_reserves: u64,
    /// The quote the curve holds for its sellers.
    pub real_quote_reserves: u64,
    pub token_total_supply: u64,
    /// The curve sold its last token: it trades no more.
    pub complete: bool,
    /// The zero key on a curve with no creator.
    pub creator: Option<Address>,
    pub is_mayhem_mode: Option<bool>,
    /// A coin that pays cashback trades with the V2 instructions.
    pub is_cashback_coin: Option<bool>,
    /// The zero key on a curve quoted in SOL.
    pub quote_mint: Option<Address>,
    /// The curve's own creator rate in basis points; 0 for the fee
    /// program's.
    pub creator_fee_bps: Option<u64>,
    /// The creator and protocol fees the curve holds until they are swept.
    pub creator_fee: Option<u64>,
    pub protocol_fees: Option<u64>,
    /// The slot the coin was created in: a trade at that slot or before
    /// pays the creation-slot tax, but the exempt creator's. 0 on an
    /// account shorter than [`BondingCurve::LEN`], as the program reads
    /// it.
    pub created_at_slot: u64,
    /// The one wallet that trades in the creation slot without the tax:
    /// the `creator` argument of the coin's creation, which a later change
    /// of creator does not move. The zero key on an account shorter than
    /// [`BondingCurve::LEN`].
    pub tax_exempt_creator: Address,
}

impl BondingCurve {
    /// The length the program brings a curve's account to at its next
    /// trade: its last forty bytes are the slot of its creation and its
    /// exempt creator.
    pub const LEN: usize = 206;
    /// The length of the first curves: the six fields every curve has.
    pub const FIRST_LEN: usize = 49;
    /// The length from which a curve has a creator rate of its own. The
    /// rate's eight bytes end at 123, and the program reads them from an
    /// account of 124 bytes on: one of 123 it charges the fee program's
    /// rate, as it does a shorter one.
    pub const OWN_RATE_LEN: usize = 124;
    /// The length from which a curve holds fees for sweeping. They are
    /// the sixteen bytes from 125, the creator's and then the protocol's,
    /// and the program reads them together, from an account of 141 bytes
    /// on: one of 133 to 140 bytes has the creator's eight bytes whole,
    /// and the program counts no fee on it, as on a shorter one.
    pub const HELD_FEES_LEN: usize = 141;

    /// The curve from its account's bytes. `None` when they are not a
    /// curve's: another discriminator, or shorter than the first curves
    /// were.
    pub fn decode(d: &[u8]) -> Option<BondingCurve> {
        if d.get(..8)? != account::BONDING_CURVE {
            return None;
        }
        Some(BondingCurve {
            virtual_token_reserves: u64_at(d, 8)?,
            virtual_quote_reserves: u64_at(d, 16)?,
            real_token_reserves: u64_at(d, 24)?,
            real_quote_reserves: u64_at(d, 32)?,
            token_total_supply: u64_at(d, 40)?,
            complete: flag_at(d, 48)?,
            creator: key_at(d, 49),
            is_mayhem_mode: flag_at(d, 81),
            is_cashback_coin: flag_at(d, 82),
            quote_mint: key_at(d, 83),
            creator_fee_bps: u64_at(d, 115).filter(|_| d.len() >= Self::OWN_RATE_LEN),
            creator_fee: u64_at(d, 125).filter(|_| d.len() >= Self::HELD_FEES_LEN),
            // The protocol's eight bytes end where the two are read from.
            protocol_fees: u64_at(d, 133),
            // Read together, from an account of today's length.
            created_at_slot: u64_at(d, 166).filter(|_| d.len() >= Self::LEN).unwrap_or(0),
            tax_exempt_creator: key_at(d, 174).unwrap_or_default(),
        })
    }

    /// The mint the curve is quoted in: wrapped SOL where the account names
    /// none.
    pub fn quote(&self) -> Address {
        self.quote_mint
            .filter(|mint| *mint != Address::default())
            .unwrap_or(WRAPPED_SOL_MINT)
    }
}

/// What a trade reads of the program's `Global` account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Global {
    /// Who a V2 trade pays the protocol fee to.
    pub fee_recipient: Option<Address>,
    /// What the migration of a curve quoted in SOL keeps out of the quote
    /// it deposits into the pool, in lamports.
    pub pool_migration_fee: Option<u64>,
    /// Who a V2 trade of a mayhem coin pays the protocol fee to.
    pub reserved_fee_recipient: Option<Address>,
    /// The wallets a trade may name as its buyback recipient, the zero keys
    /// left out.
    pub buyback_fee_recipients: Vec<Address>,
    /// The creation-slot tax, in basis points: what a trade in a coin's
    /// creation slot is charged on top of the protocol's rate, but the
    /// coin's exempt creator's ([`Global::block0_tax_of`]).
    pub block0_tax_bps: u64,
}

impl Global {
    const BUYBACK_AT: usize = 741;
    const BUYBACK_COUNT: usize = 8;
    /// The tax's eight bytes, the account's last.
    const BLOCK0_TAX_AT: usize = 1_096;
    /// Today's length.
    pub const LEN: usize = 1_104;

    /// **The creation-slot tax the account states**, in basis points,
    /// without decoding the rest of it: 0 where the bytes end before it,
    /// as the program reads an account of an earlier length. `None` when
    /// the bytes are not the program's `Global`.
    pub fn block0_tax_of(d: &[u8]) -> Option<u64> {
        if d.get(..8)? != account::GLOBAL {
            return None;
        }
        Some(u64_at(d, Self::BLOCK0_TAX_AT).unwrap_or(0))
    }

    /// `None` when the bytes are not the program's `Global`.
    pub fn decode(d: &[u8]) -> Option<Global> {
        if d.get(..8)? != account::GLOBAL {
            return None;
        }
        // The list is read whole or not at all.
        let buyback: Option<Vec<Address>> = (0..Self::BUYBACK_COUNT)
            .map(|i| key_at(d, Self::BUYBACK_AT + 32 * i))
            .collect();
        Some(Global {
            fee_recipient: key_at(d, 41),
            pool_migration_fee: u64_at(d, 146),
            reserved_fee_recipient: key_at(d, 483),
            buyback_fee_recipients: buyback
                .unwrap_or_default()
                .into_iter()
                .filter(|wallet| *wallet != Address::default())
                .collect(),
            block0_tax_bps: u64_at(d, Self::BLOCK0_TAX_AT).unwrap_or(0),
        })
    }

    /// **The buyback recipient a trade of `payer` names.** The program
    /// takes any wallet of its list; this picks one from the payer's own
    /// bytes (their exclusive-or, modulo the list), so the same payer names
    /// the same wallet and the payers spread over the list. `None` when the
    /// account lists none.
    pub fn buyback_recipient(&self, payer: &Address) -> Option<Address> {
        let list = &self.buyback_fee_recipients;
        let fold = payer.as_ref().iter().fold(0u8, |acc, byte| acc ^ byte);
        list.get(usize::from(fold).checked_rem(list.len())?)
            .copied()
    }
}

/// The three fees of a trade, in basis points: a row of [`FeeConfig`].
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
}

/// Which table of the [`FeeConfig`] a curve is charged from: its quote
/// decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeClass {
    /// Quoted in SOL: the tiers by market cap in lamports.
    Sol,
    /// Quoted in USDC: the tiers by market cap in USDC atoms.
    Stable,
    /// Any other quote: one row.
    Other,
}

impl FeeClass {
    /// The class of a curve quoted in `quote_mint`.
    pub fn of(quote_mint: &Address) -> FeeClass {
        if *quote_mint == WRAPPED_SOL_MINT || *quote_mint == Address::default() {
            FeeClass::Sol
        } else if *quote_mint == USDC_MINT {
            FeeClass::Stable
        } else {
            FeeClass::Other
        }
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

/// Why a row cannot be read off a [`FeeConfig`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeConfigError {
    /// The class's table is empty, or the bytes end before its row.
    NoRow,
    /// The class's table has several rows, or one that does not start at a
    /// market cap of zero: the row depends on the curve's market cap, which
    /// this module does not compute.
    MarketCapTiers,
}

impl FeeConfigError {
    pub const fn reason(self) -> &'static str {
        match self {
            FeeConfigError::NoRow => "the fee config has no row for this quote",
            FeeConfigError::MarketCapTiers => "the fee config has market-cap tiers",
        }
    }
}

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

    /// The row of a table that has exactly one, starting at a market cap
    /// of zero: the row of every curve. One row that starts higher leaves
    /// the curves below it to a rule this module does not know.
    fn sole(self, at: usize) -> Result<Fees, FeeConfigError> {
        match self.table(at) {
            Some((start, 1, _)) => {
                let threshold = start
                    .checked_add(16)
                    .and_then(|end| self.0.get(start..end))
                    .ok_or(FeeConfigError::NoRow)?;
                if threshold.iter().any(|byte| *byte != 0) {
                    return Err(FeeConfigError::MarketCapTiers);
                }
                self.fees_at(start.saturating_add(16))
                    .ok_or(FeeConfigError::NoRow)
            }
            Some((_, 0, _)) | None => Err(FeeConfigError::NoRow),
            Some(_) => Err(FeeConfigError::MarketCapTiers),
        }
    }

    /// **The row a curve of `class` is charged**, where the config has one
    /// row for it. A table with several rows picks by market cap and is an
    /// error here.
    pub fn row(self, class: FeeClass) -> Result<Fees, FeeConfigError> {
        let stable_at = self.table(TIERS_AT).map(|(_, _, end)| end);
        match class {
            FeeClass::Sol => self.sole(TIERS_AT),
            FeeClass::Stable => self.sole(stable_at.ok_or(FeeConfigError::NoRow)?),
            FeeClass::Other => stable_at
                .and_then(|at| self.table(at))
                .and_then(|(_, _, end)| self.fees_at(end))
                .ok_or(FeeConfigError::NoRow),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three accounts as mainnet held them (`tests/data/README.md`).
    const GLOBAL: &[u8] = include_bytes!("../tests/data/global.bin");
    const FEE_CONFIG: &[u8] = include_bytes!("../tests/data/fee-config.bin");
    const CURVE: &[u8] = include_bytes!("../tests/data/curve-token-quoted.bin");
    const CURVE_206: &[u8] = include_bytes!("../tests/data/curve-born-206.bin");

    fn key(s: &str) -> Address {
        s.parse().unwrap()
    }

    /// A curve quoted in a token, with a creator rate of its own, as the
    /// chain held it.
    #[test]
    fn a_curve_reads_as_the_chain_wrote_it() {
        // Of the length every curve had before the creation-slot tax.
        assert_eq!(CURVE.len(), 166);
        let c = BondingCurve::decode(CURVE).unwrap();
        assert_eq!(c.virtual_token_reserves, 408_017_938_695_563);
        assert_eq!(c.virtual_quote_reserves, 2_926_295_707);
        assert_eq!(c.real_token_reserves, 128_117_938_695_563);
        assert_eq!(c.real_quote_reserves, 1_813_546_262);
        assert_eq!(c.token_total_supply, 1_000_000_000_000_000);
        assert!(!c.complete);
        assert_eq!(
            c.creator,
            Some(key("E2ksnkVLvMnck1PHogLfCUrS5SsLEDho6sRZbSnFBdBt"))
        );
        assert_eq!(c.is_mayhem_mode, Some(false));
        assert_eq!(c.is_cashback_coin, Some(false));
        let quote = key("XsCPL9dNWBMvFtTmwcCA5v3xWPSMEBCszbQdiLLq6aN");
        assert_eq!(c.quote_mint, Some(quote));
        assert_eq!(c.quote(), quote);
        assert_eq!(c.creator_fee_bps, Some(100));
        assert_eq!(c.creator_fee, Some(38_527_111));
        assert_eq!(c.protocol_fees, Some(23_167_444));
        // A curve from before the tax was created at no slot a trade is
        // at, and has no exempt creator, as the program reads it.
        assert_eq!(c.created_at_slot, 0);
        assert_eq!(c.tax_exempt_creator, Address::default());
        // The virtual tokens are the real ones and the 279.9 million the
        // curve never sells: the two reserves are read from their own
        // places.
        assert_eq!(
            c.virtual_token_reserves - c.real_token_reserves,
            279_900_000_000_000
        );
    }

    /// A curve of the first layout, 49 bytes: its six fields are read, and
    /// every later one is absent, not zero. One byte less is not a curve.
    #[test]
    fn an_account_that_predates_a_field_does_not_have_it() {
        let old = BondingCurve::decode(&CURVE[..49]).unwrap();
        assert_eq!(old.virtual_token_reserves, 408_017_938_695_563);
        assert!(!old.complete);
        assert_eq!(old.creator, None);
        assert_eq!(old.quote_mint, None);
        assert_eq!(old.creator_fee_bps, None);
        assert_eq!(old.quote(), WRAPPED_SOL_MINT);
        assert_eq!(
            BondingCurve::decode(&CURVE[..BondingCurve::FIRST_LEN - 1]),
            None
        );
        assert!(BondingCurve::decode(&CURVE[..BondingCurve::FIRST_LEN]).is_some());
        assert_eq!(BondingCurve::FIRST_LEN, 49);
        // Each later field appears with its last byte, not before, and
        // the curve's own rate a byte after its last.
        for (len, has_creator, has_quote, has_rate) in [
            (80, false, false, false),
            (81, true, false, false),
            (114, true, false, false),
            (115, true, true, false),
            (122, true, true, false),
            // The rate's eight bytes are all there at 123, and the program
            // reads them from 124 on.
            (123, true, true, false),
            (124, true, true, true),
        ] {
            let c = BondingCurve::decode(&CURVE[..len]).unwrap();
            assert_eq!(c.creator.is_some(), has_creator, "{len}");
            assert_eq!(c.quote_mint.is_some(), has_quote, "{len}");
            assert_eq!(c.creator_fee_bps.is_some(), has_rate, "{len}");
        }
        // The two fees a curve holds appear together, with the last byte
        // of the second: the creator's eight bytes are all there at 133,
        // and the program reads neither before 141. Every length there
        // is, from the first curves' to the last before the tax.
        for len in BondingCurve::FIRST_LEN..=CURVE.len() {
            let c = BondingCurve::decode(&CURVE[..len]).unwrap();
            let held = len >= 141;
            assert_eq!(c.creator_fee, held.then_some(38_527_111), "{len}");
            assert_eq!(c.protocol_fees, held.then_some(23_167_444), "{len}");
        }
        assert_eq!(BondingCurve::HELD_FEES_LEN, 141);
        // Another account of the program is not a curve.
        assert_eq!(BondingCurve::decode(GLOBAL), None);
        assert_eq!(BondingCurve::decode(&[]), None);
        // The zero key in the quote's place is a curve quoted in SOL.
        let mut sol = CURVE.to_vec();
        sol[83..115].fill(0);
        assert_eq!(
            BondingCurve::decode(&sol).unwrap().quote(),
            WRAPPED_SOL_MINT
        );
    }

    /// A curve created since the creation-slot tax, as the chain held
    /// it: its last forty bytes say the slot of its creation and its
    /// exempt creator, here the creator itself.
    #[test]
    fn a_curve_of_todays_length_reads_its_creation() {
        assert_eq!(CURVE_206.len(), BondingCurve::LEN);
        assert_eq!(BondingCurve::LEN, 206);
        let c = BondingCurve::decode(CURVE_206).unwrap();
        let creator = key("FZTDCYvyd4xbY6zyPBYxiWXzRGBhJbB5F4vXJKYsNaGa");
        assert_eq!(c.created_at_slot, 474_886_809);
        assert_eq!(c.tax_exempt_creator, creator);
        assert_eq!(c.creator, Some(creator));
        assert_eq!(c.quote(), WRAPPED_SOL_MINT);
        assert_eq!(c.virtual_quote_reserves, 55_590_315_968);
        assert_eq!(c.real_quote_reserves, 25_590_315_968);
        assert_eq!(c.creator_fee, Some(27_301_096));
        assert_eq!(c.protocol_fees, Some(43_226_718));
        // The two are read from an account of today's length alone: a byte
        // shorter, or cut where the slot ends, the account is one the
        // program reads as from before the tax.
        for len in [166, 174, 205] {
            let cut = BondingCurve::decode(&CURVE_206[..len]).unwrap();
            assert_eq!(cut.created_at_slot, 0, "{len}");
            assert_eq!(cut.tax_exempt_creator, Address::default(), "{len}");
            assert_eq!(cut.creator, Some(creator));
        }
        // A longer account reads them where they are.
        let mut longer = CURVE_206.to_vec();
        longer.push(7);
        let c = BondingCurve::decode(&longer).unwrap();
        assert_eq!(
            (c.created_at_slot, c.tax_exempt_creator),
            (474_886_809, creator)
        );
    }

    #[test]
    fn the_global_account_reads_as_the_chain_wrote_it() {
        assert_eq!(GLOBAL.len(), Global::LEN);
        assert_eq!(Global::LEN, 1_104);
        let g = Global::decode(GLOBAL).unwrap();
        assert_eq!(
            g.fee_recipient,
            Some(key("2aSWZ3QXsNLVVBr1UB1HxSw7sqMRR2pv2qa5ohsTi5Gp"))
        );
        // No tax today.
        assert_eq!(g.block0_tax_bps, 0);
        assert_eq!(Global::block0_tax_of(GLOBAL), Some(0));
        assert_eq!(g.pool_migration_fee, Some(15_000_001));
        assert_eq!(
            g.reserved_fee_recipient,
            Some(key("GesfTA3X2arioaHp8bbKdjG9vJtskViWACZoYvxp4twS"))
        );
        assert_eq!(g.buyback_fee_recipients.len(), 8);
        assert_eq!(
            g.buyback_fee_recipients.first(),
            Some(&key("5YxQFdt3Tr9zJLvkFccqXVUwhdTWJQc1fFg2YPbxvxeD"))
        );
        assert_eq!(
            g.buyback_fee_recipients.last(),
            Some(&key("A7hAgCzFw14fejgCp387JUJRMNyz4j89JKnhtKU8piqW"))
        );
        assert_eq!(Global::decode(CURVE), None);
        // An account from before the buyback list has none, and one that
        // ends inside the list has none either: never a part of it.
        for len in [741, 741 + 32 * 8 - 1] {
            let g = Global::decode(&GLOBAL[..len]).unwrap();
            assert!(g.buyback_fee_recipients.is_empty(), "{len}");
            assert!(g.fee_recipient.is_some());
        }
        assert_eq!(
            Global::decode(&GLOBAL[..741 + 32 * 8])
                .unwrap()
                .buyback_fee_recipients
                .len(),
            8
        );
    }

    /// The tax is the account's last eight bytes, read whole or as none:
    /// an account that ends before them, or inside them, has no tax, as
    /// the program reads one of an earlier length.
    #[test]
    fn the_creation_slot_tax_is_the_globals_last_eight_bytes() {
        let mut taxed = GLOBAL.to_vec();
        taxed[1_096..1_104].copy_from_slice(&250u64.to_le_bytes());
        assert_eq!(Global::decode(&taxed).unwrap().block0_tax_bps, 250);
        assert_eq!(Global::block0_tax_of(&taxed), Some(250));
        for len in [1_088, 1_096, 1_103] {
            assert_eq!(Global::decode(&taxed[..len]).unwrap().block0_tax_bps, 0);
            assert_eq!(Global::block0_tax_of(&taxed[..len]), Some(0), "{len}");
        }
        // The bytes before it are the account of 1,096 bytes as it was.
        let g = Global::decode(&taxed[..1_096]).unwrap();
        assert_eq!(g.buyback_fee_recipients.len(), 8);
        // Another account is no `Global`, and has no tax.
        assert_eq!(Global::block0_tax_of(CURVE_206), None);
        assert_eq!(Global::block0_tax_of(&[]), None);
    }

    /// The pick is the exclusive-or of the payer's bytes modulo the list. A
    /// payer of 32 equal bytes folds to zero and takes the first wallet; one
    /// byte set to 5 takes the sixth.
    #[test]
    fn a_payer_always_names_the_same_buyback_wallet() {
        let g = Global::decode(GLOBAL).unwrap();
        let list = &g.buyback_fee_recipients;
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
        // A list with a zero key in it is shorter, and the pick follows.
        let mut fewer = GLOBAL.to_vec();
        fewer[741..741 + 32].fill(0);
        let g = Global::decode(&fewer).unwrap();
        assert_eq!(g.buyback_fee_recipients.len(), 7);
        assert_eq!(
            g.buyback_recipient(&Address::new_from_array([7; 32])),
            Some(list[1])
        );
        // No list, no pick: never a wallet from somewhere else.
        let none = Global::decode(&GLOBAL[..741]).unwrap();
        assert_eq!(
            none.buyback_recipient(&Address::new_from_array([7; 32])),
            None
        );
    }

    /// Mainnet's config has one row in each table: no fee to liquidity
    /// providers, 95 basis points to the protocol, 30 to the creator.
    #[test]
    fn the_fee_config_reads_as_the_chain_wrote_it() {
        assert_eq!(FEE_CONFIG.len(), 4_097);
        let c = FeeConfig::decode(FEE_CONFIG).unwrap();
        let row = Fees {
            lp: 0,
            protocol: 95,
            creator: 30,
        };
        for class in [FeeClass::Sol, FeeClass::Stable, FeeClass::Other] {
            assert_eq!(c.row(class), Ok(row), "{class:?}");
        }
        assert_eq!(row.total(), 125);
        assert!(FeeConfig::decode(GLOBAL).is_none());
    }

    /// A config written by hand, each table with its own row: a class reads
    /// its own table and no other.
    #[test]
    fn each_class_reads_its_own_table() {
        fn row(out: &mut Vec<u8>, threshold: u128, lp: u64, protocol: u64, creator: u64) {
            out.extend_from_slice(&threshold.to_le_bytes());
            for x in [lp, protocol, creator] {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
        fn config(sol: &[(u128, u64)], stable: &[(u128, u64)], other: u64) -> Vec<u8> {
            let mut d = account::FEE_CONFIG.to_vec();
            d.push(255);
            d.extend_from_slice(&[9; 32]);
            for x in [1u64, 2, 3] {
                d.extend_from_slice(&x.to_le_bytes());
            }
            for table in [sol, stable] {
                d.extend_from_slice(&(table.len() as u32).to_le_bytes());
                for (threshold, protocol) in table {
                    row(&mut d, *threshold, 0, *protocol, 7);
                }
            }
            for x in [0u64, other, 7] {
                d.extend_from_slice(&x.to_le_bytes());
            }
            d
        }
        let fees = |protocol| Fees {
            lp: 0,
            protocol,
            creator: 7,
        };
        let d = config(&[(0, 11)], &[(0, 22)], 33);
        let c = FeeConfig::decode(&d).unwrap();
        assert_eq!(c.row(FeeClass::Sol), Ok(fees(11)));
        assert_eq!(c.row(FeeClass::Stable), Ok(fees(22)));
        assert_eq!(c.row(FeeClass::Other), Ok(fees(33)));

        // Several rows pick by market cap; an empty table has no row; the
        // other classes are still read past either.
        let d = config(&[(0, 11), (1_000, 12)], &[], 33);
        let c = FeeConfig::decode(&d).unwrap();
        assert_eq!(c.row(FeeClass::Sol), Err(FeeConfigError::MarketCapTiers));
        assert_eq!(c.row(FeeClass::Stable), Err(FeeConfigError::NoRow));
        assert_eq!(c.row(FeeClass::Other), Ok(fees(33)));

        // Bytes that end inside a table are no config, and ones that end
        // before the last row have no row there.
        let whole = config(&[(0, 11)], &[(0, 22)], 33);
        assert!(FeeConfig::decode(&whole[..TIERS_AT + 4 + TIER_LEN - 1]).is_none());
        let c = FeeConfig::decode(&whole[..whole.len() - 1]).unwrap();
        assert_eq!(c.row(FeeClass::Stable), Ok(fees(22)));
        assert_eq!(c.row(FeeClass::Other), Err(FeeConfigError::NoRow));
        // A count that would run past any account is not followed.
        let mut huge = whole.clone();
        huge[TIERS_AT..TIERS_AT + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(FeeConfig::decode(&huge).is_none());
    }

    #[test]
    fn a_curve_is_charged_by_its_quote() {
        assert_eq!(FeeClass::of(&WRAPPED_SOL_MINT), FeeClass::Sol);
        assert_eq!(FeeClass::of(&Address::default()), FeeClass::Sol);
        assert_eq!(FeeClass::of(&USDC_MINT), FeeClass::Stable);
        assert_eq!(
            FeeClass::of(&Address::new_from_array([9; 32])),
            FeeClass::Other
        );
    }

    #[test]
    fn a_total_saturates() {
        let f = Fees {
            lp: u64::MAX,
            protocol: 1,
            creator: 1,
        };
        assert_eq!(f.total(), u64::MAX);
    }
}
