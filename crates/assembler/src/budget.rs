//! **The budgets a built transaction declares**, and what its message
//! names.
//!
//! - **Compute**: what each leg is declared at by its module, the `swap`
//!   instruction's own compute for each route ([`crate::envelope_units`]),
//!   and every instruction that creates a token account by what it will
//!   meet ([`dad_tx::budget::Creation`]), with
//!   [`dad_tx::budget::COMPUTE_MARGIN_PERCENT`] over the sum
//!   ([`dad_tx::budget::compute_limit`]). A leg that walks is declared
//!   from the turns its quote walked; a leg whose module could not declare
//!   it makes the limit the most a transaction has. Past 1,400,000 the
//!   route is not built (`compute_budget`), and a search that asks first
//!   ([`crate::shape`]) does not serve it.
//! - **Loaded bytes**: every account the message names, once, at 64
//!   bytes and its data, a program at its image: the `swap` program's at
//!   its deploy's held length, a venue's and what its instruction names
//!   as its module declares them, the config at its exact length, 1 KiB
//!   an account nobody holds, and 64 KiB of headroom
//!   ([`dad_tx::budget::loaded_bytes`]).
//! - **The message**: version 1, 64 keys, 64 instructions, 12 signers
//!   and 4,096 bytes, no lookup table; version 0, 64 keys, and 1,232
//!   bytes where its bytes are written. The keys and the signatures are
//!   counted here, once each, and the bytes by the format's own layout
//!   ([`Counted::wire_bytes`]): a route past a limit is declined
//!   (`wire_limit`) before a byte is written, and a shape keeps the keys
//!   and the bytes a client reserves for accounts of its own
//!   ([`crate::ShapeRequest::reserve_keys`]).

use dad_tx::budget::{self, Creation, LegUnits, Source};
use dad_tx::wire::{self as tx_wire, Version};
use dad_venue::{Address, Instruction};

use crate::route::{account_len, image_of};
use crate::{Declined, PlannedStep, Request};

/// **The compute limit**, or `compute_budget` where what is known is
/// past the most a transaction has.
pub(crate) fn compute(
    legs: &[LegUnits],
    creations: &[Creation],
) -> Result<(u32, Source), Declined> {
    budget::compute_limit(legs, creations).map_err(|_| Declined::ComputeBudget)
}

/// **What a message names, and what it loads.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counted {
    /// The accounts the message names, each once: the payer, every
    /// program and every account.
    pub keys: usize,
    /// The accounts that sign: the payer and every other an instruction
    /// says signs. The base fee is paid on each.
    pub signers: usize,
    pub loaded_bytes: u32,
    pub instructions: usize,
    /// The bytes of every instruction's accounts and data, and how many
    /// bytes the lengths of a version 0 message take besides.
    accounts_and_data: usize,
    v0_lengths: usize,
}

/// The bytes of a length as version 0 writes it: seven bits a byte.
fn compact(n: usize) -> usize {
    match n {
        0..=0x7f => 1,
        0x80..=0x3fff => 2,
        _ => 3,
    }
}

impl Counted {
    /// **The transaction's bytes**, its signatures in, as `dad_tx::wire`
    /// lays out a message of `version` with `config` in its header: what
    /// [`tx_wire::v1`] and [`tx_wire::v0`] write, to the byte.
    pub fn wire_bytes(&self, version: Version, config: &tx_wire::Config) -> usize {
        let keys = 32 * self.keys;
        let signatures = tx_wire::SIGNATURE_LEN * self.signers;
        match version {
            Version::V1 => {
                let fields = [
                    config.priority_fee.map(|_| 8),
                    config.compute_unit_limit.map(|_| 4),
                    config.loaded_accounts_data_size_limit.map(|_| 4),
                    config.heap_size.map(|_| 4),
                ]
                .into_iter()
                .flatten()
                .sum::<usize>();
                // Version, header, mask, blockhash, the two counts.
                let head = 1 + 3 + 4 + 32 + 2;
                head + keys + fields + 4 * self.instructions + self.accounts_and_data + signatures
            }
            Version::V0 => {
                // The signatures' count, the version, the header, the keys'
                // count, the blockhash, the instructions' count, a program
                // index and two lengths an instruction, no lookup table.
                compact(self.signers)
                    + signatures
                    + 1
                    + 3
                    + compact(self.keys)
                    + keys
                    + 32
                    + compact(self.instructions)
                    + self.instructions
                    + self.v0_lengths
                    + self.accounts_and_data
                    + 1
            }
        }
    }
}

/// **The keys, the signers, the loaded bytes and the instructions' bytes**
/// of the message of `instructions` paid by `payer`, for the steps of
/// `routes`.
pub(crate) fn count(
    payer: &Address,
    instructions: &[Instruction],
    routes: &[&[PlannedStep<'_>]],
    req: &Request<'_>,
    buffers: &mut Buffers,
) -> Counted {
    let (mut accounts_and_data, mut v0_lengths) = (0, 0);
    let signers = &mut buffers.signers;
    signers.clear();
    for ix in instructions {
        accounts_and_data += ix.accounts.len() + ix.data.len();
        v0_lengths += compact(ix.accounts.len()) + compact(ix.data.len());
        for meta in ix.accounts.iter().filter(|meta| meta.is_signer) {
            if meta.pubkey != *payer && !signers.contains(&meta.pubkey) {
                signers.push(meta.pubkey);
            }
        }
    }
    // The keys are the accounts the loaded bytes count, each once.
    let loaded_bytes = budget::loaded_bytes_with(
        &mut buffers.keys,
        payer,
        instructions,
        |key| account_len(routes, req, key),
        |program| image_of(routes, req, program),
    );
    Counted {
        keys: buffers.keys.len(),
        signers: 1 + signers.len(),
        loaded_bytes,
        instructions: instructions.len(),
        accounts_and_data,
        v0_lengths,
    }
}

/// **The buffers a count keeps**: the keys of a message, and its signers
/// but the payer.
#[derive(Debug, Default)]
pub(crate) struct Buffers {
    keys: Vec<Address>,
    signers: Vec<Address>,
}

/// **Whether the message fits its version**, with `reserve` keys more for
/// the client's own accounts, each 32 bytes: `wire_limit` where it does
/// not. `bytes`: its bytes are held to its version's too, as they are
/// where they are written; a version 0 message whose bytes are not
/// written is held to its keys alone (a bench runs one past 1,232 bytes).
pub(crate) fn within(
    counted: &Counted,
    version: Version,
    config: &tx_wire::Config,
    reserve: u8,
    bytes: bool,
) -> Result<(), Declined> {
    let reserve = usize::from(reserve);
    let keys = counted.keys + reserve;
    let length = counted.wire_bytes(version, config) + 32 * reserve;
    let fits = keys <= tx_wire::MAX_KEYS
        && (!bytes || length <= version.limit())
        && (version == Version::V0
            || (counted.signers <= tx_wire::MAX_SIGNERS_V1
                && counted.instructions <= tx_wire::MAX_INSTRUCTIONS_V1));
    if fits {
        Ok(())
    } else {
        Err(Declined::WireLimit)
    }
}
