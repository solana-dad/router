//! **A build's instructions in the buckets clients read them from**, in
//! the order the transaction runs them:
//!
//! - `setupInstructions`: every instruction before the first swap;
//! - `swapInstruction`: the first swap, and `swapInstructions` every swap,
//!   the two of a split;
//! - `cleanupInstruction`: the first close of a token account after the
//!   first swap, left out where there is none;
//! - `otherInstructions`: the rest after the first swap, later closes and
//!   the tip among them, in order.
//!
//! A swap is the `swap` program's instruction of a route, or a venue's
//! own on a step sent alone: the build says which ([`Built::swaps`]).
//! `computeBudgetInstructions` is empty: a version 1 message declares its
//! budget in its header.
//!
//! **A build's id** ([`build_id`]) is what the router has always called
//! it: the first 16 bytes of the SHA-256 of `dad-build-id/v1` and, for
//! each instruction the build wrote itself (not the system's, the token
//! programs', the associated token program's or the compute budget's),
//! its program, its number of accounts (2 bytes), the length of its data
//! (4 bytes, both little-endian) and its data; in hexadecimal. It names
//! the same build whatever a client changes of the plumbing around it (a
//! priority fee, a tip, who pays), so a transaction that landed is found
//! by it.

use dad_assembler::Built;
use dad_token::address::{
    ASSOCIATED_TOKEN_PROGRAM, COMPUTE_BUDGET_PROGRAM, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM,
    TOKEN_PROGRAM,
};
use dad_venue::{Address, Instruction};

use crate::shapes::InstructionJson;

/// The token programs' instruction that closes an account.
const CLOSE_ACCOUNT: u8 = 9;

/// **A build's instructions, in their buckets.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Buckets {
    pub setup: Vec<InstructionJson>,
    pub swap: InstructionJson,
    pub swaps: Vec<InstructionJson>,
    pub cleanup: Option<InstructionJson>,
    pub other: Vec<InstructionJson>,
}

/// Whether an instruction closes a token account.
fn closes(ix: &Instruction) -> bool {
    (ix.program_id == TOKEN_PROGRAM || ix.program_id == TOKEN_2022_PROGRAM)
        && ix.data.first() == Some(&CLOSE_ACCOUNT)
}

/// **`built`'s instructions in their buckets**; `None` for a build with
/// no swap, which a build never is.
pub fn of(built: &Built) -> Option<Buckets> {
    let swap_at = |at: usize| built.swaps.iter().any(|swap| usize::from(*swap) == at);
    let mut setup = Vec::new();
    let mut swaps = Vec::new();
    let mut cleanup = None;
    let mut other = Vec::new();
    for (at, ix) in built.instructions.iter().enumerate() {
        let written = InstructionJson::of(ix);
        if swap_at(at) {
            swaps.push(written);
        } else if swaps.is_empty() {
            setup.push(written);
        } else if cleanup.is_none() && closes(ix) {
            cleanup = Some(written);
        } else {
            other.push(written);
        }
    }
    Some(Buckets {
        swap: swaps.first()?.clone(),
        setup,
        swaps,
        cleanup,
        other,
    })
}

/// The programs whose instructions are plumbing around a build, not its
/// own.
const PLUMBING: [Address; 5] = [
    SYSTEM_PROGRAM,
    TOKEN_PROGRAM,
    TOKEN_2022_PROGRAM,
    ASSOCIATED_TOKEN_PROGRAM,
    COMPUTE_BUDGET_PROGRAM,
];

/// What a build's id hashes first.
const BUILD_ID_DOMAIN: &[u8] = b"dad-build-id/v1";

/// **A build's id**, as the [module](self) says: `None` for instructions
/// none of which is the build's own.
pub fn build_id(instructions: &[Instruction]) -> Option<String> {
    let head = |ix: &Instruction| {
        let mut head = [0u8; 38];
        head[..32].copy_from_slice(ix.program_id.as_ref());
        // Transaction account and data counts fit their wire widths.
        head[32..34].copy_from_slice(&(ix.accounts.len() as u16).to_le_bytes());
        head[34..].copy_from_slice(&(ix.data.len() as u32).to_le_bytes());
        head
    };
    let mut authored = instructions
        .iter()
        .filter(|ix| !PLUMBING.contains(&ix.program_id));
    let first = authored.next()?;
    let digest = if let Some(second) = authored.next() {
        let authored: Vec<_> = [first, second].into_iter().chain(authored).collect();
        let heads: Vec<_> = authored.iter().map(|ix| head(ix)).collect();
        let mut parts: Vec<&[u8]> = Vec::with_capacity(1 + 2 * authored.len());
        parts.push(BUILD_ID_DOMAIN);
        for (head, ix) in heads.iter().zip(&authored) {
            parts.push(head);
            parts.push(&ix.data);
        }
        dad_wire::pda::sha256v(&parts)
    } else {
        dad_wire::pda::sha256v(&[BUILD_ID_DOMAIN, &head(first), &first.data])
    };
    let mut hex = String::with_capacity(32);
    for byte in &digest[..16] {
        hex.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        hex.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
    }
    Some(hex)
}
