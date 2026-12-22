//! **The accounts a quote reads**, decoded without panicking: the program's
//! list of dollars, a dollar's own account, and M's multiplier in its mint.

use dad_token::mint;
use dad_venue::{Address, Refusal};

use crate::price::ONE;
use crate::program::{account, Dollar, Yield, M, POOL};

fn address(data: &[u8], at: usize) -> Option<Address> {
    let bytes = data.get(at..)?.first_chunk()?;
    Some(Address::new_from_array(*bytes))
}

fn word(data: &[u8], at: usize) -> Option<u64> {
    let bytes = data.get(at..)?.first_chunk()?;
    Some(u64::from_le_bytes(*bytes))
}

/// The entries of `size` bytes of the list at `at`, which starts with their
/// number, and where it ends.
fn list(data: &[u8], at: usize, size: usize) -> Option<(&[u8], usize)> {
    let count = u32::from_le_bytes(*data.get(at..)?.first_chunk()?);
    let start = at.checked_add(4)?;
    let len = usize::try_from(count).ok()?.checked_mul(size)?;
    let end = start.checked_add(len)?;
    Some((data.get(start..end)?, end))
}

/// **The program's one account**: the dollars it swaps.
#[derive(Debug, Clone, Copy)]
pub struct Listed<'a> {
    /// Each one's program, mint and token program, end to end.
    entries: &'a [u8],
}

impl Listed<'_> {
    /// Where the list of who may take M out starts, which the dollars'
    /// follows.
    const LISTS_AT: usize = 41;
    const ENTRY: usize = 96;

    pub fn decode(data: &[u8]) -> Option<Listed<'_>> {
        if !data.starts_with(&account::POOL) {
            return None;
        }
        let (_, end) = list(data, Listed::LISTS_AT, 32)?;
        let (entries, _) = list(data, end, Listed::ENTRY)?;
        Some(Listed { entries })
    }

    /// Whether the program swaps `dollar`.
    pub fn has(&self, dollar: &Dollar) -> bool {
        self.entries
            .as_chunks::<{ Listed::ENTRY }>()
            .0
            .iter()
            .any(|entry| {
                address(entry, 0) == Some(dollar.program)
                    && address(entry, 32) == Some(dollar.mint)
                    && address(entry, 64) == Some(dollar.token_program)
            })
    }
}

/// **A dollar's own account**, as far as a swap reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Terms {
    /// Whether the dollar's program lets [`POOL`] mint it and burn it.
    pub lets: bool,
    /// Where an atom is worth more as M earns.
    pub index: Option<Index>,
}

/// **What an atom was worth when it was last counted**, in trillionths of a
/// dollar, beside what one of M was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Index {
    /// The part of what M earns the dollar's issuer keeps, in
    /// ten-thousandths.
    pub fee: u64,
    pub of_m: u64,
    pub own: u64,
}

impl Terms {
    /// Where its issuer is about to change, after which every other field
    /// is 32 bytes on.
    const NEXT_ADMIN_AT: usize = 40;

    /// `None` where it is not `dollar`'s, backed by M.
    pub fn decode(data: &[u8], dollar: &Dollar) -> Option<Terms> {
        if !data.starts_with(&account::DOLLAR) {
            return None;
        }
        let mint_at = match data.get(Terms::NEXT_ADMIN_AT)? {
            0 => Terms::NEXT_ADMIN_AT + 1,
            1 => Terms::NEXT_ADMIN_AT + 33,
            _ => return None,
        };
        if address(data, mint_at)? != dollar.mint || address(data, mint_at + 32)? != M {
            return None;
        }
        // An address of M's own program and three bumps, then how it earns.
        let earns_at = mint_at + 99;
        if *data.get(earns_at)? != dollar.earns as u8 {
            return None;
        }
        let (index, after) = match dollar.earns {
            Yield::None => (None, 1),
            Yield::Scaled => {
                let index = Index {
                    fee: word(data, earns_at + 1)?,
                    of_m: word(data, earns_at + 9)?,
                    own: word(data, earns_at + 17)?,
                };
                (Some(index), 25)
            }
            Yield::PaidOut => (None, 57),
        };
        let (who, _) = list(data, earns_at + after, 32)?;
        let lets = who.as_chunks::<32>().0.contains(&POOL.to_bytes());
        Some(Terms { lets, index })
    }
}

/// The type of the extension that says what an atom of a mint is worth, and
/// where the multiplier set last is in it.
const SCALED: u16 = 25;
const MULTIPLIER_AT: usize = 48;

/// **What an atom of M is worth**, in trillionths of a dollar, from its
/// mint: the multiplier set last, whether or not its time has come, as the
/// programs read it.
pub fn index_of_m(mint: &[u8]) -> Result<u64, Refusal> {
    const NOT_SCALED: Refusal = Refusal::Degenerate("M's mint has no multiplier");
    let mut found = None;
    for entry in mint::extensions(mint)? {
        let (kind, value) = entry?;
        if kind == SCALED && found.is_none() {
            found = Some(value);
        }
    }
    let bits = found.and_then(|value| word(value, MULTIPLIER_AT));
    let index = f64::from_bits(bits.ok_or(NOT_SCALED)?) * ONE as f64;
    // Truncated, as the programs do; what no u64 holds, and what is not a
    // number, is no index.
    match index.trunc() {
        index if index >= 1.0 && index < u64::MAX as f64 => Ok(index as u64),
        _ => Err(NOT_SCALED),
    }
}
