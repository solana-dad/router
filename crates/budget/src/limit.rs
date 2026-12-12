//! The limit the operator sets, and what is wrong with one that is not.

use std::fmt;

use crate::ledger::{FACTOR, HEADROOM_PERCENT};

/// The variable the limit is read from.
pub const VARIABLE: &str = "DAD_ROUTER_MEMORY_MAX_GB";

/// A GiB, the unit the limit is written in.
pub const GIB: u64 = 1 << 30;

/// The most memory a process may hold, in bytes: one GiB at least.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Limit {
    bytes: u64,
}

impl Limit {
    /// The limit in `var`: unset is no limit (`Ok(None)`); a value that
    /// does not read as a decimal number of GiB, 0, or under 1 is an error
    /// that names the variable and what it holds. Never a default.
    pub fn from_env(var: &str) -> Result<Option<Limit>, BudgetError> {
        match std::env::var_os(var) {
            None => Ok(None),
            Some(value) => match value.to_str() {
                Some(text) => Limit::parse(var, text).map(Some),
                None => Err(BudgetError::Limit {
                    name: var.to_string(),
                    value: value.to_string_lossy().into_owned(),
                    why: LimitWhy::NotText,
                }),
            },
        }
    }

    /// The limit `value` says, a decimal number of GiB (`8`, `4.5`), read
    /// for `name`, the variable or the setting it comes from, which the
    /// error names. Digits, and at most one point with digits after it;
    /// nothing else, no space, sign or unit.
    pub fn parse(name: &str, value: &str) -> Result<Limit, BudgetError> {
        let fail = |why| BudgetError::Limit {
            name: name.to_string(),
            value: value.to_string(),
            why,
        };
        let (whole, fraction) = match value.split_once('.') {
            Some((whole, fraction)) => (whole, Some(fraction)),
            None => (value, None),
        };
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !digits(whole) || !fraction.is_none_or(digits) {
            return Err(fail(LimitWhy::NotANumber));
        }
        let mut gib: u128 = 0;
        for b in whole.bytes() {
            gib = gib * 10 + u128::from(b - b'0');
            if gib > u128::from(u64::MAX / GIB) {
                return Err(fail(LimitWhy::TooLarge));
            }
        }
        // The fraction to 18 digits: past them a GiB is less than a byte.
        let (mut numerator, mut denominator) = (0u128, 1u128);
        for b in fraction.unwrap_or("").bytes().take(18) {
            numerator = numerator * 10 + u128::from(b - b'0');
            denominator *= 10;
        }
        let bytes = gib * u128::from(GIB) + numerator * u128::from(GIB) / denominator;
        if !value.bytes().any(|b| (b'1'..=b'9').contains(&b)) {
            return Err(fail(LimitWhy::Zero));
        }
        if bytes < u128::from(GIB) {
            return Err(fail(LimitWhy::UnderOne));
        }
        u64::try_from(bytes)
            .map(|bytes| Limit { bytes })
            .map_err(|_| fail(LimitWhy::TooLarge))
    }

    /// A limit of `bytes`, if it is one GiB at least.
    pub fn from_bytes(bytes: u64) -> Option<Limit> {
        (bytes >= GIB).then_some(Limit { bytes })
    }

    /// The limit, in bytes.
    pub fn bytes(self) -> u64 {
        self.bytes
    }

    /// The bytes the ledger shares among its parts: the limit less 5 %,
    /// over 1.38, rounded down.
    pub fn budget(self) -> u64 {
        let kept = u128::from(self.bytes) * u128::from(100 - HEADROOM_PERCENT);
        (kept * u128::from(FACTOR.1) / (100 * u128::from(FACTOR.0))) as u64
    }
}

/// Why a value is no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitWhy {
    /// Not text the variable can hold.
    NotText,
    /// Not a decimal number.
    NotANumber,
    /// 0: a limit of no memory.
    Zero,
    /// Under 1 GiB.
    UnderOne,
    /// More bytes than 64 bits count.
    TooLarge,
}

impl LimitWhy {
    /// The words that say it.
    pub fn words(self) -> &'static str {
        match self {
            LimitWhy::NotText => "is not text",
            LimitWhy::NotANumber => "is not a decimal number of GiB",
            LimitWhy::Zero => "is 0, a limit of no memory",
            LimitWhy::UnderOne => "is under 1 GiB",
            LimitWhy::TooLarge => "is more bytes than 64 bits count",
        }
    }
}

/// What stops a ledger from being made: a limit that does not read, or
/// parts that do not fit together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BudgetError {
    /// The limit's variable, or the setting `name`, holds no limit.
    Limit {
        name: String,
        value: String,
        why: LimitWhy,
    },
    /// A part with no name.
    Unnamed,
    /// Two parts of one name.
    Twice(&'static str),
    /// More parts than a [`PartId`](crate::PartId) numbers.
    TooManyParts(usize),
    /// A part whose bound is not of its tier's kind: a fixed part has
    /// bytes, a memo a share, the state tier the rest.
    Mismatched(&'static str),
    /// The memos' shares, in basis points of the budget, past
    /// [`MEMO_BPS_MAX`](crate::MEMO_BPS_MAX).
    Shares(u32),
    /// The fixed parts and the memos leave the state tier nothing.
    TooSmall { budget: u64, others: u64 },
}

impl fmt::Display for BudgetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BudgetError::Limit { name, value, why } => write!(
                f,
                "{name} = {value:?} {}: it is the most memory the router may hold, a decimal number \
                 of GiB, at least 1; unset, the router holds what it is sent",
                why.words()
            ),
            BudgetError::Unnamed => write!(f, "a part of the ledger has no name"),
            BudgetError::Twice(name) => write!(f, "two parts of the ledger are named {name}"),
            BudgetError::TooManyParts(n) => write!(f, "{n} parts, and a ledger numbers 256"),
            BudgetError::Mismatched(name) => write!(
                f,
                "part {name}: a fixed part is bounded in bytes, a memo by a share, the state tier by the rest"
            ),
            BudgetError::Shares(bps) => write!(
                f,
                "the memos take {bps} basis points of the budget, past {}",
                crate::MEMO_BPS_MAX
            ),
            BudgetError::TooSmall { budget, others } => write!(
                f,
                "a budget of {budget} bytes leaves the accounts nothing beside {others} for the other parts: \
                 raise {VARIABLE}"
            ),
        }
    }
}

impl std::error::Error for BudgetError {}
