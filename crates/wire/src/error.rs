//! The errors of `swap` (SPEC §13): one per cause, the leg in the number.
//!
//! The program returns `ProgramError::Custom(e.code())`, that is
//! `SWAP_ERROR_BASE + n`; [`decode`] goes the other way for whoever reads a
//! failed transaction. Number 24 is reserved (it was `RentAllowanceExceeded`):
//! it is not a variant and it does not decode.
//!
//! The six families carry the index (the step, or the coverage bit) in the
//! number: 32 slots each, zero CU to report it, no `msg!`.

use crate::consts::SWAP_ERROR_BASE;

/// The slots of each family: `MAX_STEPS`.
pub const FAMILY_WIDTH: u32 = 32;

pub const LEG_RATE_BASE: u32 = 6300;
pub const LEG_IMPACT_BASE: u32 = 6332;
pub const LEG_PRICE_LIMIT_BASE: u32 = 6364;
pub const LEG_NO_EFFECT_BASE: u32 = 6396;
pub const LEG_PATCH_BASE: u32 = 6428;
pub const COVERAGE_BASE: u32 = 6460;

// `from_number` relies on the families being contiguous.
const _: () = assert!(
    LEG_IMPACT_BASE == LEG_RATE_BASE + FAMILY_WIDTH
        && LEG_PRICE_LIMIT_BASE == LEG_IMPACT_BASE + FAMILY_WIDTH
        && LEG_NO_EFFECT_BASE == LEG_PRICE_LIMIT_BASE + FAMILY_WIDTH
        && LEG_PATCH_BASE == LEG_NO_EFFECT_BASE + FAMILY_WIDTH
        && COVERAGE_BASE == LEG_PATCH_BASE + FAMILY_WIDTH
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SwapError {
    BadTag,
    OpsVersionTooNew,
    ReservedNotZero,
    Paused,
    MissingDeadline,
    DeadlineExpired,
    ClaimOnForeignAccount,
    MinOutPatchNotAllowed,
    VenueSlotMismatch,
    VenueTombstoned,
    HopChainBroken,
    IllegalSignerMeta,
    UndeclaredUserDelta,
    ClaimBelowFloor,
    ClaimAboveCap,
    UserAccountIdentityChanged,
    UserAccountFrozen,
    PayerAccountEscaped,
    MintExtensionDenied,
    AccountExtensionDenied,
    AtaGateMismatch,
    SiblingTouchesUserAccount,
    RateExponentOutOfRange,
    TooManyUserAccounts,
    RetiredOp,
    MalformedWire,
    UnknownOpcode,
    AccountIndexOutOfRange,
    BadPayer,
    BadConfig,
    FeeTooHigh,
    SlackTooHigh,
    FeeAccountInvalid,
    DuplicateClaim,
    FreshNotEmpty,
    VenueNotAllowed,
    ImpactNotAllowed,
    BadLegAccount,
    LegNotInStep,
    BuiltinStepInvalid,
    SystemAccountWithData,
    RecipientInvalid,
    DuplicateAccount,
    ZeroAmount,
    ArithmeticOverflow,
    Unauthorized,
    BadAdminArgs,
    ProgramDenylisted,
    AlreadyInitialized,
    VenueListFull,
    /// 6300 + i: the slack budget does not cover leg `i` (or `actual_out == 0`).
    LegRate(u8),
    /// 6332 + i: realized impact above the cap of `IMPACT`.
    LegImpact(u8),
    /// 6364 + i: degenerate price limit.
    LegPriceLimit(u8),
    /// 6396 + i: `DATA_CHANGED` did not change.
    LegNoEffect(u8),
    /// 6428 + i: the `expect` of a patch does not match.
    LegPatch(u8),
    /// 6460 + b: bit `b` of the coverage is missing (§5 point 10).
    Coverage(u8),
}

use SwapError::*;

/// The single errors, in table order (1..=51 without 24).
pub const SINGLE: [SwapError; 50] = [
    BadTag,
    OpsVersionTooNew,
    ReservedNotZero,
    Paused,
    MissingDeadline,
    DeadlineExpired,
    ClaimOnForeignAccount,
    MinOutPatchNotAllowed,
    VenueSlotMismatch,
    VenueTombstoned,
    HopChainBroken,
    IllegalSignerMeta,
    UndeclaredUserDelta,
    ClaimBelowFloor,
    ClaimAboveCap,
    UserAccountIdentityChanged,
    UserAccountFrozen,
    PayerAccountEscaped,
    MintExtensionDenied,
    AccountExtensionDenied,
    AtaGateMismatch,
    SiblingTouchesUserAccount,
    RateExponentOutOfRange,
    TooManyUserAccounts,
    RetiredOp,
    MalformedWire,
    UnknownOpcode,
    AccountIndexOutOfRange,
    BadPayer,
    BadConfig,
    FeeTooHigh,
    SlackTooHigh,
    FeeAccountInvalid,
    DuplicateClaim,
    FreshNotEmpty,
    VenueNotAllowed,
    ImpactNotAllowed,
    BadLegAccount,
    LegNotInStep,
    BuiltinStepInvalid,
    SystemAccountWithData,
    RecipientInvalid,
    DuplicateAccount,
    ZeroAmount,
    ArithmeticOverflow,
    Unauthorized,
    BadAdminArgs,
    ProgramDenylisted,
    AlreadyInitialized,
    VenueListFull,
];

/// The reserved number: `RentAllowanceExceeded` no longer exists (SPEC §0).
pub const RESERVED_NUMBER: u32 = 24;

impl SwapError {
    /// The `n` of the SPEC §13 table. The index of a family goes up to 31;
    /// beyond that it saturates at 31, so a family never spills into the
    /// next one (the program never builds one: there are 32 steps).
    pub const fn number(self) -> u32 {
        const fn fam(base: u32, i: u8) -> u32 {
            let i = if (i as u32) < FAMILY_WIDTH {
                i as u32
            } else {
                FAMILY_WIDTH - 1
            };
            base + i
        }
        match self {
            BadTag => 1,
            OpsVersionTooNew => 2,
            ReservedNotZero => 3,
            Paused => 4,
            MissingDeadline => 5,
            DeadlineExpired => 6,
            ClaimOnForeignAccount => 7,
            MinOutPatchNotAllowed => 8,
            VenueSlotMismatch => 9,
            VenueTombstoned => 10,
            HopChainBroken => 11,
            IllegalSignerMeta => 12,
            UndeclaredUserDelta => 13,
            ClaimBelowFloor => 14,
            ClaimAboveCap => 15,
            UserAccountIdentityChanged => 16,
            UserAccountFrozen => 17,
            PayerAccountEscaped => 18,
            MintExtensionDenied => 19,
            AccountExtensionDenied => 20,
            AtaGateMismatch => 21,
            SiblingTouchesUserAccount => 22,
            RateExponentOutOfRange => 23,
            TooManyUserAccounts => 25,
            RetiredOp => 26,
            MalformedWire => 27,
            UnknownOpcode => 28,
            AccountIndexOutOfRange => 29,
            BadPayer => 30,
            BadConfig => 31,
            FeeTooHigh => 32,
            SlackTooHigh => 33,
            FeeAccountInvalid => 34,
            DuplicateClaim => 35,
            FreshNotEmpty => 36,
            VenueNotAllowed => 37,
            ImpactNotAllowed => 38,
            BadLegAccount => 39,
            LegNotInStep => 40,
            BuiltinStepInvalid => 41,
            SystemAccountWithData => 42,
            RecipientInvalid => 43,
            DuplicateAccount => 44,
            ZeroAmount => 45,
            ArithmeticOverflow => 46,
            Unauthorized => 47,
            BadAdminArgs => 48,
            ProgramDenylisted => 49,
            AlreadyInitialized => 50,
            VenueListFull => 51,
            LegRate(i) => fam(LEG_RATE_BASE, i),
            LegImpact(i) => fam(LEG_IMPACT_BASE, i),
            LegPriceLimit(i) => fam(LEG_PRICE_LIMIT_BASE, i),
            LegNoEffect(i) => fam(LEG_NO_EFFECT_BASE, i),
            LegPatch(i) => fam(LEG_PATCH_BASE, i),
            Coverage(b) => fam(COVERAGE_BASE, b),
        }
    }

    /// The `ProgramError::Custom` code: `SWAP_ERROR_BASE + number()`.
    pub const fn code(self) -> u32 {
        SWAP_ERROR_BASE + self.number()
    }

    /// The inverse of [`number`](Self::number): `None` for 24, for 0 and for
    /// every number outside the table.
    pub const fn from_number(n: u32) -> Option<SwapError> {
        if n >= 1 && n <= 51 {
            if n == RESERVED_NUMBER {
                return None;
            }
            let ix = if n < RESERVED_NUMBER { n - 1 } else { n - 2 };
            return Some(SINGLE[ix as usize]);
        }
        // The families are contiguous: 6300..6492, 32 slots each.
        if n < LEG_RATE_BASE || n >= COVERAGE_BASE + FAMILY_WIDTH {
            return None;
        }
        let i = ((n - LEG_RATE_BASE) % FAMILY_WIDTH) as u8;
        Some(match (n - LEG_RATE_BASE) / FAMILY_WIDTH {
            0 => LegRate(i),
            1 => LegImpact(i),
            2 => LegPriceLimit(i),
            3 => LegNoEffect(i),
            4 => LegPatch(i),
            _ => Coverage(i),
        })
    }

    /// The inverse of [`code`](Self::code). A code outside our range (an
    /// error that bubbled up from a callee, a builtin) is `None`.
    pub const fn from_code(code: u32) -> Option<SwapError> {
        if code < SWAP_ERROR_BASE {
            return None;
        }
        Self::from_number(code - SWAP_ERROR_BASE)
    }

    /// The name in the table, without the family index.
    pub const fn name(self) -> &'static str {
        match self {
            BadTag => "BadTag",
            OpsVersionTooNew => "OpsVersionTooNew",
            ReservedNotZero => "ReservedNotZero",
            Paused => "Paused",
            MissingDeadline => "MissingDeadline",
            DeadlineExpired => "DeadlineExpired",
            ClaimOnForeignAccount => "ClaimOnForeignAccount",
            MinOutPatchNotAllowed => "MinOutPatchNotAllowed",
            VenueSlotMismatch => "VenueSlotMismatch",
            VenueTombstoned => "VenueTombstoned",
            HopChainBroken => "HopChainBroken",
            IllegalSignerMeta => "IllegalSignerMeta",
            UndeclaredUserDelta => "UndeclaredUserDelta",
            ClaimBelowFloor => "ClaimBelowFloor",
            ClaimAboveCap => "ClaimAboveCap",
            UserAccountIdentityChanged => "UserAccountIdentityChanged",
            UserAccountFrozen => "UserAccountFrozen",
            PayerAccountEscaped => "PayerAccountEscaped",
            MintExtensionDenied => "MintExtensionDenied",
            AccountExtensionDenied => "AccountExtensionDenied",
            AtaGateMismatch => "AtaGateMismatch",
            SiblingTouchesUserAccount => "SiblingTouchesUserAccount",
            RateExponentOutOfRange => "RateExponentOutOfRange",
            TooManyUserAccounts => "TooManyUserAccounts",
            RetiredOp => "RetiredOp",
            MalformedWire => "MalformedWire",
            UnknownOpcode => "UnknownOpcode",
            AccountIndexOutOfRange => "AccountIndexOutOfRange",
            BadPayer => "BadPayer",
            BadConfig => "BadConfig",
            FeeTooHigh => "FeeTooHigh",
            SlackTooHigh => "SlackTooHigh",
            FeeAccountInvalid => "FeeAccountInvalid",
            DuplicateClaim => "DuplicateClaim",
            FreshNotEmpty => "FreshNotEmpty",
            VenueNotAllowed => "VenueNotAllowed",
            ImpactNotAllowed => "ImpactNotAllowed",
            BadLegAccount => "BadLegAccount",
            LegNotInStep => "LegNotInStep",
            BuiltinStepInvalid => "BuiltinStepInvalid",
            SystemAccountWithData => "SystemAccountWithData",
            RecipientInvalid => "RecipientInvalid",
            DuplicateAccount => "DuplicateAccount",
            ZeroAmount => "ZeroAmount",
            ArithmeticOverflow => "ArithmeticOverflow",
            Unauthorized => "Unauthorized",
            BadAdminArgs => "BadAdminArgs",
            ProgramDenylisted => "ProgramDenylisted",
            AlreadyInitialized => "AlreadyInitialized",
            VenueListFull => "VenueListFull",
            LegRate(_) => "LegRate",
            LegImpact(_) => "LegImpact",
            LegPriceLimit(_) => "LegPriceLimit",
            LegNoEffect(_) => "LegNoEffect",
            LegPatch(_) => "LegPatch",
            Coverage(_) => "Coverage",
        }
    }

    /// The index of a family (the step, or the coverage bit); `None` for a
    /// single error.
    pub const fn index(self) -> Option<u8> {
        match self {
            LegRate(i) | LegImpact(i) | LegPriceLimit(i) | LegNoEffect(i) | LegPatch(i)
            | Coverage(i) => Some(i),
            _ => None,
        }
    }
}

/// [`SwapError::from_code`], under the name SPEC §13 gives it.
pub const fn decode(code: u32) -> Option<SwapError> {
    SwapError::from_code(code)
}

/// The coverage of §5 point 10: the first required bit that is missing, the
/// lowest one, becomes `Coverage(b)`.
pub const fn check_coverage(required: u16, have: u16) -> Result<(), SwapError> {
    let missing = required & !have;
    if missing == 0 {
        Ok(())
    } else {
        Err(Coverage(missing.trailing_zeros() as u8))
    }
}

impl core::fmt::Display for SwapError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.index() {
            Some(i) => write!(f, "{}({}) [{}]", self.name(), i, self.number()),
            None => write!(f, "{} [{}]", self.name(), self.number()),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for SwapError {}

#[cfg(test)]
mod tests {
    use super::*;

    const FAMILIES: [fn(u8) -> SwapError; 6] = [
        LegRate,
        LegImpact,
        LegPriceLimit,
        LegNoEffect,
        LegPatch,
        Coverage,
    ];

    #[test]
    fn singles_are_numbered_as_the_table() {
        let mut want = 1u32;
        for e in SINGLE {
            if want == RESERVED_NUMBER {
                want += 1;
            }
            assert_eq!(e.number(), want, "{e:?}");
            want += 1;
        }
        assert_eq!(want, 52);
        assert_eq!(MalformedWire.number(), 27);
        assert_eq!(VenueListFull.number(), 51);
        assert_eq!(TooManyUserAccounts.number(), 25);
    }

    #[test]
    fn every_error_round_trips() {
        for e in SINGLE {
            assert_eq!(SwapError::from_number(e.number()), Some(e));
            assert_eq!(SwapError::from_code(e.code()), Some(e));
            assert_eq!(decode(e.code()), Some(e));
            assert!(!e.name().is_empty());
        }
        for make in FAMILIES {
            for i in 0..FAMILY_WIDTH as u8 {
                let e = make(i);
                assert_eq!(SwapError::from_code(e.code()), Some(e), "{e:?}");
                assert_eq!(e.index(), Some(i));
            }
        }
    }

    #[test]
    fn families_are_the_table_and_do_not_overlap() {
        assert_eq!(LegRate(0).number(), 6300);
        assert_eq!(LegImpact(0).number(), 6332);
        assert_eq!(LegPriceLimit(0).number(), 6364);
        assert_eq!(LegNoEffect(0).number(), 6396);
        assert_eq!(LegPatch(0).number(), 6428);
        assert_eq!(Coverage(8).number(), 6468);
        let mut seen = std::collections::BTreeSet::new();
        for e in SINGLE {
            assert!(seen.insert(e.number()));
        }
        for make in FAMILIES {
            for i in 0..FAMILY_WIDTH as u8 {
                assert!(seen.insert(make(i).number()), "{:?}", make(i));
            }
        }
        // An index above 31 stays in its family.
        assert_eq!(LegRate(200).number(), LegRate(31).number());
        assert_eq!(LegImpact(32).number(), 6363);
    }

    #[test]
    fn the_reserved_and_foreign_codes_do_not_decode() {
        assert_eq!(SwapError::from_number(24), None);
        assert_eq!(SwapError::from_code(SWAP_ERROR_BASE + 24), None);
        assert_eq!(SwapError::from_code(SWAP_ERROR_BASE), None);
        assert_eq!(SwapError::from_code(1), None, "Token InsufficientFunds");
        assert_eq!(SwapError::from_code(SWAP_ERROR_BASE + 52), None);
        assert_eq!(SwapError::from_code(SWAP_ERROR_BASE + 6299), None);
        assert_eq!(SwapError::from_code(SWAP_ERROR_BASE + 6492), None);
        assert_eq!(SwapError::from_code(u32::MAX), None);
        assert_eq!(BadTag.code(), 0x5357_0001);
    }

    #[test]
    fn coverage_names_the_lowest_missing_bit() {
        assert_eq!(check_coverage(0b111, 0b111), Ok(()));
        assert_eq!(check_coverage(0b1110, 0b0010), Err(Coverage(2)));
        assert_eq!(check_coverage(0x3F, 0), Err(Coverage(0)));
    }
}
