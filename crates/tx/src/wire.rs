//! **An unsigned transaction, in the bytes a validator reads**: version 0
//! and version 1, with no lookup table.
//!
//! The bytes are written here, field by field. Every signature is 64 zero
//! bytes in its place: whoever signs writes over them
//! ([`Unsigned::signature_at`]). Nothing here signs or sends.
//!
//! A lookup table never raised the number of accounts a transaction may
//! name: it made the bytes shorter. A caller whose transaction does not
//! fit version 0's 1,232 bytes asks for version 1, which has 4,096 and
//! takes no table.

use std::ops::Range;

use solana_address::Address;
use solana_instruction::Instruction;

use crate::message::{Compiler, Header, TooManyKeys};

/// The most bytes of a legacy or version 0 transaction: a larger one is
/// dropped by the network.
pub const MAX_BYTES_V0: usize = 1_232;
/// The most bytes of a version 1 transaction.
pub const MAX_BYTES_V1: usize = 4_096;
/// The most accounts a transaction names, in either version: the payer,
/// every program and every account.
pub const MAX_KEYS: usize = 64;
/// The most instructions of a version 1 message.
pub const MAX_INSTRUCTIONS_V1: usize = 64;
/// The most signatures of a version 1 transaction.
pub const MAX_SIGNERS_V1: usize = 12;
/// The heap a version 1 message may ask for: a multiple of 1,024 bytes
/// between these two.
pub const MIN_HEAP_V1: u32 = 32 * 1_024;
pub const MAX_HEAP_V1: u32 = 256 * 1_024;

/// The bytes of a signature.
pub const SIGNATURE_LEN: usize = 64;
/// The first byte of a versioned message: the high bit, and the version.
const VERSION_0: u8 = 0x80;
const VERSION_1: u8 = 0x81;

/// A transaction's version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Version {
    V0,
    V1,
}

impl Version {
    pub const fn number(self) -> u8 {
        match self {
            Version::V0 => 0,
            Version::V1 => 1,
        }
    }

    /// The most bytes a transaction of this version has.
    pub const fn limit(self) -> usize {
        match self {
            Version::V0 => MAX_BYTES_V0,
            Version::V1 => MAX_BYTES_V1,
        }
    }
}

/// **What a version 1 message says of its own resources**, in its header.
///
/// In version 1 the compute budget program's instructions set nothing: the
/// limits are here. A field left out is zero to the runtime, not the
/// default of version 0: without the compute limit and the loaded-bytes
/// limit a transaction fails before it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Config {
    /// The priority fee, a total in lamports: not a price a unit.
    pub priority_fee: Option<u64>,
    pub compute_unit_limit: Option<u32>,
    pub loaded_accounts_data_size_limit: Option<u32>,
    pub heap_size: Option<u32>,
}

impl Config {
    /// The two limits always, the priority fee only when one is paid.
    pub const fn budget(compute_units: u32, loaded_bytes: u32, priority_fee: u64) -> Config {
        Config {
            priority_fee: if priority_fee > 0 {
                Some(priority_fee)
            } else {
                None
            },
            compute_unit_limit: Some(compute_units),
            loaded_accounts_data_size_limit: Some(loaded_bytes),
            heap_size: None,
        }
    }

    /// Which fields follow, one bit each; the priority fee takes two.
    fn mask(&self) -> u32 {
        let mut mask = 0;
        if self.priority_fee.is_some() {
            mask |= 0b11;
        }
        if self.compute_unit_limit.is_some() {
            mask |= 0b100;
        }
        if self.loaded_accounts_data_size_limit.is_some() {
            mask |= 0b1000;
        }
        if self.heap_size.is_some() {
            mask |= 0b1_0000;
        }
        mask
    }
}

/// **What a price a compute unit costs on a limit**, as the chain charges
/// it: `price × units / 10⁶` lamports, rounded up. It is what a version 0
/// transaction with that price and that limit pays, and so what a version
/// 1 header carries for the same fee.
pub fn priority_fee(micro_lamports_a_unit: u64, units: u32) -> u64 {
    let fee = (u128::from(micro_lamports_a_unit) * u128::from(units)).div_ceil(1_000_000);
    u64::try_from(fee).unwrap_or(u64::MAX)
}

/// Why a message is refused by the reader of its own format, before any
/// program runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    /// More than [`MAX_SIGNERS_V1`] accounts sign.
    TooManySigners,
    /// More than [`MAX_INSTRUCTIONS_V1`] instructions.
    TooManyInstructions,
    /// More than [`MAX_KEYS`] accounts.
    TooManyAccounts,
    /// A heap that is not a multiple of 1,024 bytes between
    /// [`MIN_HEAP_V1`] and [`MAX_HEAP_V1`].
    HeapSize,
    /// An instruction calls the payer as its program.
    PayerIsAProgram,
    /// An instruction names more than 255 accounts.
    InstructionAccounts,
    /// An instruction carries more than 65,535 bytes of data.
    InstructionData,
}

impl Invalid {
    /// The words `solana-message` has for the same refusal, for a caller
    /// whose clients already read them. They name the reader's check, not
    /// always the case: a heap out of range is said not to be a multiple
    /// of 1,024, and the payer called as a program an index out of bounds.
    pub const fn as_the_reader_says(self) -> &'static str {
        match self {
            Invalid::TooManySigners => "too many signatures (max 12)",
            Invalid::TooManyInstructions => "too many instructions (max 64)",
            Invalid::TooManyAccounts => "too many addresses (max 64)",
            Invalid::HeapSize => "heap size must be a multiple of 1024",
            Invalid::PayerIsAProgram => "instruction account index out of bounds",
            Invalid::InstructionAccounts => "instruction has too many accounts (max 255)",
            Invalid::InstructionData => "instruction data too large (max 65535 bytes)",
        }
    }
}

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Invalid::TooManySigners => "more than 12 signatures",
            Invalid::TooManyInstructions => "more than 64 instructions",
            Invalid::TooManyAccounts => "more than 64 accounts",
            Invalid::HeapSize => {
                "a heap that is not a multiple of 1,024 bytes between 32 and 256 KiB"
            }
            Invalid::PayerIsAProgram => "an instruction calls the payer as its program",
            Invalid::InstructionAccounts => "an instruction of more than 255 accounts",
            Invalid::InstructionData => "an instruction of more than 65,535 bytes of data",
        })
    }
}

/// Why there is no transaction to give. Only [`Failure::TooLarge`] is the
/// limit of a version's bytes: a caller that answers "too large" for the
/// others sends its client looking for bytes to save where saving none
/// would help.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The message does not compile: it names more accounts than an index
    /// reaches.
    Compile(TooManyKeys),
    /// Version 0 writes a length in sixteen bits, and an instruction's
    /// data, its accounts or the instructions themselves are more.
    Length,
    /// The reader of the version refuses the message's shape; `keys` is
    /// how many accounts it names.
    Invalid {
        version: Version,
        keys: usize,
        why: Invalid,
    },
    /// The bytes are past the version's limit.
    TooLarge { bytes: usize, limit: usize },
}

impl Failure {
    /// A fixed label a caller counts: `wire_limit` only for the bytes.
    pub const fn label(&self) -> &'static str {
        match self {
            Failure::Compile(_) => "message does not compile for this payer and instruction set",
            Failure::Length => "serializer failed on a compiled message",
            Failure::Invalid {
                version: Version::V0,
                ..
            } => "compiled message fails v0 validation",
            Failure::Invalid {
                version: Version::V1,
                ..
            } => "compiled message fails v1 validation",
            Failure::TooLarge { .. } => "wire_limit",
        }
    }

    /// `true` only for the bytes past the limit.
    pub const fn is_limit(&self) -> bool {
        matches!(self, Failure::TooLarge { .. })
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Compile(why) => write!(f, "compile message: {why}"),
            Failure::Length => f.write_str("a length past the sixteen bits version 0 writes"),
            Failure::Invalid { version, keys, why } => write!(
                f,
                "v{} message ({keys} account keys): {why}",
                version.number()
            ),
            Failure::TooLarge { bytes, limit } => {
                write!(f, "{bytes} bytes, past the {limit} of its version")
            }
        }
    }
}

impl std::error::Error for Failure {}

/// **A transaction with its signatures still to write**: its bytes, who
/// signs, and where each signature goes.
///
/// Signing is the caller's: it signs [`Unsigned::message`] with each
/// signer's key and writes the 64 bytes with [`Unsigned::sign`]. The
/// fields are read through methods, so the bytes and the places of the
/// signatures cannot come apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsigned {
    version: Version,
    bytes: Vec<u8>,
    signers: Vec<Address>,
    /// Where the first signature starts.
    signatures_at: usize,
}

impl Unsigned {
    pub fn version(&self) -> Version {
        self.version
    }

    /// The whole transaction. A signature not written yet is 64 zero
    /// bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Who signs, in the order of the signatures: the payer first.
    pub fn signers(&self) -> &[Address] {
        &self.signers
    }

    /// The place of `signer` among the signatures. `None` for an account
    /// that does not sign.
    pub fn slot_of(&self, signer: &Address) -> Option<usize> {
        self.signers.iter().position(|key| key == signer)
    }

    /// Where in [`Unsigned::bytes`] the signature of `slot` is.
    pub fn signature_at(&self, slot: usize) -> Option<Range<usize>> {
        (slot < self.signers.len()).then(|| {
            let start = self.signatures_at + slot * SIGNATURE_LEN;
            start..start + SIGNATURE_LEN
        })
    }

    /// The bytes that are signed: the message, without the signatures.
    pub fn message(&self) -> &[u8] {
        let signatures = self.signers.len() * SIGNATURE_LEN;
        match self.version {
            // Signatures first, after their count.
            Version::V0 => &self.bytes[self.signatures_at + signatures..],
            // Signatures last.
            Version::V1 => &self.bytes[..self.signatures_at],
        }
    }

    /// Writes the signature of `slot` in its place. `false`, and nothing
    /// written, for a slot the transaction does not have.
    pub fn sign(&mut self, slot: usize, signature: &[u8; SIGNATURE_LEN]) -> bool {
        match self.signature_at(slot) {
            Some(place) => {
                self.bytes[place].copy_from_slice(signature);
                true
            }
            None => false,
        }
    }

    /// The transaction, if it is within its version's limit.
    pub fn within_limit(self) -> Result<Unsigned, Failure> {
        let (bytes, limit) = (self.bytes.len(), self.version.limit());
        if bytes > limit {
            return Err(Failure::TooLarge { bytes, limit });
        }
        Ok(self)
    }

    /// The bytes as base64: what a node's `sendTransaction` takes when it
    /// is told `encoding: base64`.
    pub fn base64(&self) -> String {
        base64(&self.bytes)
    }
}

/// A length in one to three bytes, seven bits each, the low ones first.
fn compact_u16(out: &mut Vec<u8>, n: u16) {
    let mut rest = n;
    loop {
        let low = (rest & 0x7f) as u8;
        rest >>= 7;
        if rest == 0 {
            out.push(low);
            return;
        }
        out.push(low | 0x80);
    }
}

/// A length version 0 writes: it has sixteen bits.
fn length(n: usize) -> Result<u16, Failure> {
    u16::try_from(n).map_err(|_| Failure::Length)
}

/// **The version 0 transaction of `instructions`, paid by `payer`**, with
/// no lookup table.
///
/// The message is held to what the format's own reader refuses of one this
/// crate compiles: the payer called as a program. What the runtime caps
/// when the transaction runs is not checked here: the accounts it may
/// lock ([`MAX_KEYS`], which [`crate::message::keys`] counts), and the
/// limits newer validators put on an instruction.
///
/// The bytes are not held to [`MAX_BYTES_V0`] either: a caller that says
/// by how much a transaction is too large reads them, and
/// [`Unsigned::within_limit`] refuses the ones that are.
pub fn v0(
    payer: &Address,
    instructions: &[Instruction],
    blockhash: &[u8; 32],
) -> Result<Unsigned, Failure> {
    v0_with(&mut Compiler::new(), payer, instructions, blockhash)
}

/// [`v0`], compiled in buffers the caller keeps.
pub fn v0_with(
    compiler: &mut Compiler,
    payer: &Address,
    instructions: &[Instruction],
    blockhash: &[u8; 32],
) -> Result<Unsigned, Failure> {
    let header = compiler
        .compile(payer, instructions)
        .map_err(Failure::Compile)?;
    let keys = compiler.keys();
    if instructions.iter().any(|ix| ix.program_id == *payer) {
        return Err(Failure::Invalid {
            version: Version::V0,
            keys: keys.len(),
            why: Invalid::PayerIsAProgram,
        });
    }
    let signers = keys[..usize::from(header.signers).min(keys.len())].to_vec();
    let mut bytes = Vec::with_capacity(512);
    compact_u16(&mut bytes, length(signers.len())?);
    let signatures_at = bytes.len();
    bytes.resize(signatures_at + signers.len() * SIGNATURE_LEN, 0);
    bytes.push(VERSION_0);
    bytes.extend_from_slice(&[
        header.signers,
        header.readonly_signers,
        header.readonly_others,
    ]);
    compact_u16(&mut bytes, length(keys.len())?);
    for key in keys {
        bytes.extend_from_slice(key.as_ref());
    }
    bytes.extend_from_slice(blockhash);
    compact_u16(&mut bytes, length(instructions.len())?);
    for ix in instructions {
        bytes.push(index(compiler, &ix.program_id)?);
        compact_u16(&mut bytes, length(ix.accounts.len())?);
        for meta in &ix.accounts {
            bytes.push(index(compiler, &meta.pubkey)?);
        }
        compact_u16(&mut bytes, length(ix.data.len())?);
        bytes.extend_from_slice(&ix.data);
    }
    // No lookup table.
    compact_u16(&mut bytes, 0);
    Ok(Unsigned {
        version: Version::V0,
        bytes,
        signers,
        signatures_at,
    })
}

/// The index of a key the compiler compiled: every key an instruction
/// names is one.
fn index(compiler: &Compiler, key: &Address) -> Result<u8, Failure> {
    compiler.index_of(key).ok_or(Failure::Compile(TooManyKeys))
}

/// What the reader of a version 1 message refuses, in its order.
fn validate(
    header: &Header,
    keys: usize,
    payer: &Address,
    instructions: &[Instruction],
    config: &Config,
) -> Result<(), Invalid> {
    if usize::from(header.signers) > MAX_SIGNERS_V1 {
        return Err(Invalid::TooManySigners);
    }
    if instructions.len() > MAX_INSTRUCTIONS_V1 {
        return Err(Invalid::TooManyInstructions);
    }
    if keys > MAX_KEYS {
        return Err(Invalid::TooManyAccounts);
    }
    if let Some(heap) = config.heap_size {
        if heap % 1_024 != 0 || !(MIN_HEAP_V1..=MAX_HEAP_V1).contains(&heap) {
            return Err(Invalid::HeapSize);
        }
    }
    for ix in instructions {
        if ix.program_id == *payer {
            return Err(Invalid::PayerIsAProgram);
        }
        if ix.accounts.len() > usize::from(u8::MAX) {
            return Err(Invalid::InstructionAccounts);
        }
        if ix.data.len() > usize::from(u16::MAX) {
            return Err(Invalid::InstructionData);
        }
    }
    Ok(())
}

/// **The version 1 transaction of `instructions`, paid by `payer`**, with
/// `config` in its header. The message is held to what a validator
/// refuses of one (64 accounts, 64 instructions, 12 signatures, a program
/// that is not the payer); the bytes are not held to [`MAX_BYTES_V1`]
/// here ([`Unsigned::within_limit`]).
pub fn v1(
    payer: &Address,
    instructions: &[Instruction],
    blockhash: &[u8; 32],
    config: &Config,
) -> Result<Unsigned, Failure> {
    v1_with(&mut Compiler::new(), payer, instructions, blockhash, config)
}

/// [`v1`], compiled in buffers the caller keeps.
pub fn v1_with(
    compiler: &mut Compiler,
    payer: &Address,
    instructions: &[Instruction],
    blockhash: &[u8; 32],
    config: &Config,
) -> Result<Unsigned, Failure> {
    let header = compiler
        .compile(payer, instructions)
        .map_err(Failure::Compile)?;
    let keys = compiler.keys();
    validate(&header, keys.len(), payer, instructions, config).map_err(|why| Failure::Invalid {
        version: Version::V1,
        keys: keys.len(),
        why,
    })?;
    let signers = keys[..usize::from(header.signers).min(keys.len())].to_vec();
    let mut bytes = Vec::with_capacity(1_024);
    bytes.push(VERSION_1);
    bytes.extend_from_slice(&[
        header.signers,
        header.readonly_signers,
        header.readonly_others,
    ]);
    bytes.extend_from_slice(&config.mask().to_le_bytes());
    bytes.extend_from_slice(blockhash);
    // Both counts fit a byte: the message was held to 64 of each.
    bytes.push(instructions.len() as u8);
    bytes.push(keys.len() as u8);
    for key in keys {
        bytes.extend_from_slice(key.as_ref());
    }
    if let Some(fee) = config.priority_fee {
        bytes.extend_from_slice(&fee.to_le_bytes());
    }
    for field in [
        config.compute_unit_limit,
        config.loaded_accounts_data_size_limit,
        config.heap_size,
    ]
    .into_iter()
    .flatten()
    {
        bytes.extend_from_slice(&field.to_le_bytes());
    }
    // Every instruction's head, then every instruction's accounts and data.
    for ix in instructions {
        bytes.extend_from_slice(&[index(compiler, &ix.program_id)?, ix.accounts.len() as u8]);
        bytes.extend_from_slice(&(ix.data.len() as u16).to_le_bytes());
    }
    for ix in instructions {
        for meta in &ix.accounts {
            bytes.push(index(compiler, &meta.pubkey)?);
        }
        bytes.extend_from_slice(&ix.data);
    }
    // The signatures last, with no count: the reader takes it from the
    // header.
    let signatures_at = bytes.len();
    bytes.resize(signatures_at + signers.len() * SIGNATURE_LEN, 0);
    Ok(Unsigned {
        version: Version::V1,
        bytes,
        signers,
        signatures_at,
    })
}

/// Base64 with the standard alphabet and padding.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for (place, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            // A chunk of n bytes has n + 1 characters, then padding.
            if place <= chunk.len() {
                out.push(ALPHABET[(group >> shift) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ix;
    use dad_token::address::SYSTEM_PROGRAM;
    use solana_instruction::AccountMeta;

    fn key(n: u8) -> Address {
        let mut bytes = [0u8; 32];
        bytes[0] = n;
        Address::new_from_array(bytes)
    }

    const BLOCKHASH: [u8; 32] = [7; 32];

    /// **Version 0, byte for byte**: a transfer of one lamport.
    #[test]
    fn a_version_0_transaction_byte_for_byte() {
        let (payer, to) = (key(1), key(2));
        let tx = v0(&payer, &[ix::transfer(&payer, &to, 1)], &BLOCKHASH).unwrap();
        let b = tx.bytes();
        // One signature: its count, then 64 zero bytes.
        assert_eq!(b[0], 1);
        assert_eq!(b[1..65], [0u8; 64]);
        // The version, then the header: one signer, none read only, one
        // account that does not sign and is only read (the system program).
        assert_eq!(b[65], 0x80);
        assert_eq!(b[66..69], [1, 0, 1]);
        // The accounts, after their count.
        assert_eq!(b[69], 3);
        assert_eq!(b[70..102], payer.to_bytes());
        assert_eq!(b[102..134], to.to_bytes());
        assert_eq!(b[134..166], SYSTEM_PROGRAM.to_bytes());
        assert_eq!(b[166..198], BLOCKHASH);
        // One instruction: its program's index, its accounts after their
        // count, its data after its length.
        assert_eq!(b[198], 1);
        assert_eq!(b[199..203], [2, 2, 0, 1]);
        assert_eq!(b[203], 12);
        assert_eq!(b[204..208], 2u32.to_le_bytes());
        assert_eq!(b[208..216], 1u64.to_le_bytes());
        // No lookup table, and nothing after.
        assert_eq!(b[216], 0);
        assert_eq!(b.len(), 217);

        assert_eq!(tx.version(), Version::V0);
        assert_eq!(tx.signers(), [payer]);
        assert_eq!(tx.signature_at(0), Some(1..65));
        assert_eq!(tx.signature_at(1), None);
        assert_eq!(tx.message(), &b[65..]);
        assert_eq!((tx.slot_of(&payer), tx.slot_of(&to)), (Some(0), None));
        assert_eq!(tx.clone().into_bytes(), b);
    }

    /// **Version 1, byte for byte**: the same transfer, with a priority fee
    /// and the two limits in its header.
    #[test]
    fn a_version_1_transaction_byte_for_byte() {
        let (payer, to) = (key(1), key(2));
        let config = Config::budget(300_000, 65_536, 5_000);
        let tx = v1(&payer, &[ix::transfer(&payer, &to, 1)], &BLOCKHASH, &config).unwrap();
        let b = tx.bytes();
        assert_eq!(b[0], 0x81);
        assert_eq!(b[1..4], [1, 0, 1]);
        // Which fields of the config follow: the priority fee is two bits,
        // then the compute limit and the loaded-bytes limit.
        assert_eq!(b[4..8], 0b1111u32.to_le_bytes());
        assert_eq!(b[8..40], BLOCKHASH);
        // The two counts, a byte each.
        assert_eq!(b[40..42], [1, 3]);
        assert_eq!(b[42..74], payer.to_bytes());
        assert_eq!(b[74..106], to.to_bytes());
        assert_eq!(b[106..138], SYSTEM_PROGRAM.to_bytes());
        // The config's values, in the order of their bits.
        assert_eq!(b[138..146], 5_000u64.to_le_bytes());
        assert_eq!(b[146..150], 300_000u32.to_le_bytes());
        assert_eq!(b[150..154], 65_536u32.to_le_bytes());
        // The instruction's head (program, accounts, data length), then its
        // accounts and its data.
        assert_eq!(b[154..158], [2, 2, 12, 0]);
        assert_eq!(b[158..160], [0, 1]);
        assert_eq!(b[160..164], 2u32.to_le_bytes());
        assert_eq!(b[164..172], 1u64.to_le_bytes());
        // The signature last, with no count before it.
        assert_eq!(b[172..236], [0u8; 64]);
        assert_eq!(b.len(), 236);

        assert_eq!(tx.version(), Version::V1);
        assert_eq!(tx.signature_at(0), Some(172..236));
        assert_eq!(tx.message(), &b[..172]);
    }

    /// Three instructions, each with its own program, accounts and data.
    fn three() -> [Instruction; 3] {
        [
            Instruction {
                program_id: key(200),
                accounts: vec![AccountMeta::new(key(3), false)],
                data: vec![0xA1, 0xA2],
            },
            Instruction {
                program_id: key(201),
                accounts: vec![
                    AccountMeta::new(key(4), false),
                    AccountMeta::new(key(3), false),
                ],
                data: vec![0xB1],
            },
            Instruction {
                program_id: key(202),
                accounts: vec![],
                data: vec![0xC1, 0xC2, 0xC3],
            },
        ]
    }

    /// **Instructions keep their order.** Version 0 writes each whole, one
    /// after the other; version 1 writes every head, then every
    /// instruction's accounts and data.
    #[test]
    fn instructions_are_written_in_their_order() {
        let payer = key(1);
        // The accounts: the payer, 3 and 4 written to, the three programs.
        let tx = v0(&payer, &three(), &BLOCKHASH).unwrap();
        let b = tx.bytes();
        let at = 1 + 64 + 1 + 3 + 1 + 6 * 32 + 32;
        assert_eq!(b[66..69], [1, 0, 3]);
        assert_eq!(
            b[at..],
            [
                3, // three instructions
                3, 1, 1, 2, 0xA1, 0xA2, // program 200: account 3, two bytes
                4, 2, 2, 1, 1, 0xB1, // program 201: accounts 4 and 3, one byte
                5, 0, 3, 0xC1, 0xC2, 0xC3, // program 202: no account, three bytes
                0,    // no lookup table
            ]
        );
        let tx = v1(&payer, &three(), &BLOCKHASH, &Config::default()).unwrap();
        let b = tx.bytes();
        assert_eq!(b[40..42], [3, 6]);
        let at = 1 + 3 + 4 + 32 + 2 + 6 * 32;
        assert_eq!(
            b[at..b.len() - 64],
            [
                3, 1, 2, 0, // program 200: one account, two bytes
                4, 2, 1, 0, // program 201: two accounts, one byte
                5, 0, 3, 0, // program 202: no account, three bytes
                1, 0xA1, 0xA2, // then the accounts and the data of each
                2, 1, 0xB1, //
                0xC1, 0xC2, 0xC3,
            ]
        );
    }

    /// A field the config leaves out takes no bit and no bytes; a heap size
    /// is the last field.
    #[test]
    fn a_version_1_header_carries_only_what_is_set() {
        let (payer, to) = (key(1), key(2));
        let transfer = [ix::transfer(&payer, &to, 1)];
        let bare = v1(&payer, &transfer, &BLOCKHASH, &Config::default()).unwrap();
        assert_eq!(bare.bytes()[4..8], [0; 4]);
        assert_eq!(bare.bytes().len(), 236 - 16);
        // No fee: the two limits alone.
        let unpaid = Config::budget(300_000, 65_536, 0);
        assert_eq!(unpaid.priority_fee, None);
        let tx = v1(&payer, &transfer, &BLOCKHASH, &unpaid).unwrap();
        assert_eq!(tx.bytes()[4..8], 0b1100u32.to_le_bytes());
        assert_eq!(tx.bytes()[138..142], 300_000u32.to_le_bytes());
        assert_eq!(tx.bytes()[142..146], 65_536u32.to_le_bytes());
        let heap = Config {
            heap_size: Some(64 * 1_024),
            ..Config::default()
        };
        let tx = v1(&payer, &transfer, &BLOCKHASH, &heap).unwrap();
        assert_eq!(tx.bytes()[4..8], 0b1_0000u32.to_le_bytes());
        assert_eq!(tx.bytes()[138..142], 65_536u32.to_le_bytes());
        let every = Config {
            priority_fee: Some(1),
            compute_unit_limit: Some(2),
            loaded_accounts_data_size_limit: Some(3),
            heap_size: Some(32 * 1_024),
        };
        let tx = v1(&payer, &transfer, &BLOCKHASH, &every).unwrap();
        assert_eq!(tx.bytes()[4..8], 0b1_1111u32.to_le_bytes());
        assert_eq!(tx.bytes()[138..146], 1u64.to_le_bytes());
        assert_eq!(tx.bytes()[146..150], 2u32.to_le_bytes());
        assert_eq!(tx.bytes()[150..154], 3u32.to_le_bytes());
        assert_eq!(tx.bytes()[154..158], 32_768u32.to_le_bytes());
    }

    /// **Every signer has its 64 bytes**, in the order of the message's
    /// accounts: in version 0 after their count, in version 1 at the end.
    /// A signature is written in its own place and nowhere else, and the
    /// bytes that are signed do not move.
    #[test]
    fn every_signer_has_its_place() {
        let (payer, second, third) = (key(9), key(3), key(5));
        let instructions = [
            ix::transfer(&payer, &key(2), 1),
            ix::close_account(&key(50), &key(4), &payer, &second),
            ix::close_account(&key(50), &key(6), &payer, &third),
        ];
        let mut old = v0(&payer, &instructions, &BLOCKHASH).unwrap();
        assert_eq!(old.signers(), [payer, second, third]);
        assert_eq!(old.bytes()[0], 3);
        assert_eq!(old.signature_at(0), Some(1..65));
        assert_eq!(old.signature_at(1), Some(65..129));
        assert_eq!(old.signature_at(2), Some(129..193));
        assert_eq!(old.signature_at(3), None);
        assert_eq!(old.bytes()[193], 0x80);
        assert_eq!(old.bytes()[194..197], [3, 2, 2]);
        let signed = old.message().to_vec();
        assert_eq!(signed, old.bytes()[193..]);
        // The third signature, written: its 64 bytes and no other.
        assert!(old.sign(2, &[0xEE; 64]));
        assert_eq!(old.bytes()[..129], {
            let mut start = [0u8; 129];
            start[0] = 3;
            start
        });
        assert_eq!(old.bytes()[129..193], [0xEE; 64]);
        assert_eq!(old.message(), signed);
        assert!(!old.sign(3, &[0xEE; 64]));

        let mut new = v1(&payer, &instructions, &BLOCKHASH, &Config::default()).unwrap();
        assert_eq!(new.signers(), [payer, second, third]);
        let end = new.bytes().len();
        assert_eq!(new.signature_at(0), Some(end - 192..end - 128));
        assert_eq!(new.signature_at(1), Some(end - 128..end - 64));
        assert_eq!(new.signature_at(2), Some(end - 64..end));
        assert_eq!(new.signature_at(3), None);
        assert_eq!(
            (
                new.slot_of(&second),
                new.slot_of(&third),
                new.slot_of(&key(2))
            ),
            (Some(1), Some(2), None)
        );
        assert!(new.bytes()[end - 192..].iter().all(|b| *b == 0));
        let signed = new.message().to_vec();
        assert_eq!(signed, new.bytes()[..end - 192]);
        assert!(new.sign(1, &[0xDD; 64]));
        assert_eq!(new.bytes()[end - 192..end - 128], [0; 64]);
        assert_eq!(new.bytes()[end - 128..end - 64], [0xDD; 64]);
        assert_eq!(new.bytes()[end - 64..], [0; 64]);
        assert_eq!(new.message(), signed);
        assert!(!new.sign(3, &[0xDD; 64]));
        assert_eq!(new.bytes().len(), end);
    }

    /// A length of version 0 is one to three bytes, seven bits a byte.
    #[test]
    fn a_length_is_seven_bits_a_byte() {
        for (n, bytes) in [
            (0u16, vec![0]),
            (1, vec![1]),
            (127, vec![0x7f]),
            (128, vec![0x80, 1]),
            (255, vec![0xff, 1]),
            (16_383, vec![0xff, 0x7f]),
            (16_384, vec![0x80, 0x80, 1]),
            (u16::MAX, vec![0xff, 0xff, 3]),
        ] {
            let mut out = Vec::new();
            compact_u16(&mut out, n);
            assert_eq!(out, bytes, "{n}");
        }
        // An instruction of 200 bytes of data and 130 accounts.
        let wide = Instruction {
            program_id: key(200),
            accounts: (0..130).map(|_| AccountMeta::new(key(2), false)).collect(),
            data: vec![9; 200],
        };
        let tx = v0(&key(1), &[wide], &BLOCKHASH).unwrap();
        // count, signature, version, header, 3 keys, blockhash, 1
        // instruction, its program.
        let at = 1 + 64 + 1 + 3 + 1 + 3 * 32 + 32 + 1 + 1;
        assert_eq!(tx.bytes()[at..at + 2], [0x82, 1]);
        assert_eq!(tx.bytes()[at + 2 + 130..at + 2 + 132], [0xc8, 1]);
    }

    /// The bytes are given whatever their length, and the limit is said
    /// apart: 1,232 bytes for version 0, 4,096 for version 1.
    #[test]
    fn the_limit_is_the_versions() {
        let payer = key(1);
        // 217 bytes with twelve of data: 1,232 with 1,026, the length of
        // the data taking one byte more.
        let sized = |data: usize| Instruction {
            program_id: SYSTEM_PROGRAM,
            accounts: vec![
                AccountMeta::new(payer, true),
                AccountMeta::new(key(2), false),
            ],
            data: vec![0; data],
        };
        let at_limit = v0(&payer, &[sized(1_026)], &BLOCKHASH).unwrap();
        assert_eq!(at_limit.bytes().len(), 1_232);
        assert!(at_limit.clone().within_limit().is_ok());
        let over = v0(&payer, &[sized(1_027)], &BLOCKHASH).unwrap();
        assert_eq!(
            over.within_limit(),
            Err(Failure::TooLarge {
                bytes: 1_233,
                limit: 1_232
            })
        );
        // The same instructions fit version 1, which has 4,096: 220 bytes
        // with twelve of data and no config.
        let fits = v1(&payer, &[sized(1_027)], &BLOCKHASH, &Config::default()).unwrap();
        assert_eq!(fits.bytes().len(), 220 - 12 + 1_027);
        assert!(fits.within_limit().is_ok());
        let at_limit = v1(&payer, &[sized(3_888)], &BLOCKHASH, &Config::default()).unwrap();
        assert_eq!(at_limit.bytes().len(), 4_096);
        assert!(at_limit.within_limit().is_ok());
        let over = v1(&payer, &[sized(3_889)], &BLOCKHASH, &Config::default()).unwrap();
        let failure = over.within_limit().unwrap_err();
        assert_eq!(
            failure,
            Failure::TooLarge {
                bytes: 4_097,
                limit: 4_096
            }
        );
        assert!(failure.is_limit());
        assert_eq!(failure.label(), "wire_limit");
        assert_eq!(
            failure.to_string(),
            "4097 bytes, past the 4096 of its version"
        );
        assert_eq!((Version::V0.limit(), Version::V1.limit()), (1_232, 4_096));
        assert_eq!((Version::V0.number(), Version::V1.number()), (0, 1));
        assert_eq!(SIGNATURE_LEN, 64);
    }

    /// `programs` instructions of one program, each naming `accounts_each`
    /// accounts of its own.
    fn many(programs: u8, accounts_each: u8, signs: bool) -> Vec<Instruction> {
        (0..programs)
            .map(|p| Instruction {
                program_id: key(200),
                accounts: (0..accounts_each)
                    .map(|a| AccountMeta {
                        pubkey: {
                            let mut bytes = [0u8; 32];
                            bytes[0] = 100;
                            bytes[1] = p;
                            bytes[2] = a;
                            Address::new_from_array(bytes)
                        },
                        is_signer: signs,
                        is_writable: false,
                    })
                    .collect(),
                data: vec![],
            })
            .collect()
    }

    fn refused(result: Result<Unsigned, Failure>) -> (usize, Invalid) {
        match result {
            Err(
                failure @ Failure::Invalid {
                    version: Version::V1,
                    keys,
                    why,
                },
            ) => {
                assert!(!failure.is_limit());
                assert_eq!(failure.label(), "compiled message fails v1 validation");
                (keys, why)
            }
            other => panic!("{other:?}"),
        }
    }

    /// **What version 1 refuses, by its name, and never as a size.** Each
    /// at its bound, and at the bound the counts are written whole: 64
    /// accounts, 64 instructions, 12 signatures, 255 accounts and 65,535
    /// bytes of data in an instruction.
    #[test]
    fn version_1_refuses_a_shape_by_its_name() {
        let payer = key(1);
        let build = |instructions: &[Instruction], config: Config| {
            v1(&payer, instructions, &BLOCKHASH, &config)
        };
        let plain = Config::default();
        // The payer, the program and 62 accounts are 64.
        let full = build(&many(1, 62, false), plain).unwrap();
        assert_eq!(full.bytes()[40..42], [1, 64]);
        assert_eq!(
            refused(build(&many(1, 63, false), plain)),
            (65, Invalid::TooManyAccounts)
        );
        // The payer and eleven more signers.
        let signed = build(&many(1, 11, true), plain).unwrap();
        assert_eq!(signed.bytes()[1..4], [12, 11, 1]);
        assert_eq!(signed.signers().len(), 12);
        assert_eq!(
            refused(build(&many(1, 12, true), plain)),
            (14, Invalid::TooManySigners)
        );
        // Sixty-four instructions.
        let busy = build(&many(64, 0, false), plain).unwrap();
        assert_eq!(busy.bytes()[40..42], [64, 2]);
        assert_eq!(
            refused(build(&many(65, 0, false), plain)),
            (2, Invalid::TooManyInstructions)
        );
        // A heap between 32 and 256 KiB, in whole KiB.
        assert_eq!((MIN_HEAP_V1, MAX_HEAP_V1), (32_768, 262_144));
        let heap = |heap_size: u32| Config {
            heap_size: Some(heap_size),
            ..Config::default()
        };
        for good in [32 * 1_024, 33 * 1_024, 256 * 1_024] {
            assert!(build(&many(1, 1, false), heap(good)).is_ok(), "{good}");
        }
        for bad in [0, 31 * 1_024, 32 * 1_024 + 1, 257 * 1_024] {
            assert_eq!(
                refused(build(&many(1, 1, false), heap(bad))),
                (3, Invalid::HeapSize),
                "{bad}"
            );
        }
        // The payer called as a program: the system program paying for a
        // transfer.
        let own = [ix::transfer(&SYSTEM_PROGRAM, &key(2), 1)];
        assert_eq!(
            refused(v1(&SYSTEM_PROGRAM, &own, &BLOCKHASH, &plain)),
            (2, Invalid::PayerIsAProgram)
        );
        // An instruction of 255 accounts is written with its count, one of
        // 256 is refused.
        let mut wide = many(1, 1, false);
        wide[0].accounts = vec![wide[0].accounts[0].clone(); 255];
        let tx = build(&wide, plain).unwrap();
        let head = 1 + 3 + 4 + 32 + 2 + 3 * 32;
        assert_eq!(tx.bytes()[head..head + 4], [2, 255, 0, 0]);
        let one_more = wide[0].accounts[0].clone();
        wide[0].accounts.push(one_more);
        assert_eq!(
            refused(build(&wide, plain)),
            (3, Invalid::InstructionAccounts)
        );
        // Data of 65,535 bytes is written with its length, one byte more
        // is refused.
        let mut long = many(1, 1, false);
        long[0].data = vec![0; 65_535];
        let tx = build(&long, plain).unwrap();
        assert_eq!(tx.bytes()[head..head + 4], [2, 1, 0xff, 0xff]);
        assert_eq!(tx.bytes().len(), head + 4 + 1 + 65_535 + 64);
        long[0].data.push(0);
        assert_eq!(refused(build(&long, plain)), (3, Invalid::InstructionData));
    }

    /// With two things wrong the reader names the first it checks: the
    /// signatures, the instructions, the accounts, the heap, then each
    /// instruction's program, accounts and data.
    #[test]
    fn version_1_refuses_in_the_readers_order() {
        let payer = key(1);
        let plain = Config::default();
        let bad_heap = Config {
            heap_size: Some(0),
            ..plain
        };
        let why = |instructions: &[Instruction], config: Config| {
            refused(v1(&payer, instructions, &BLOCKHASH, &config)).1
        };
        // Thirteen signers and sixty-five instructions.
        let mut both = many(65, 0, false);
        both[0] = many(1, 12, true).remove(0);
        assert_eq!(why(&both, plain), Invalid::TooManySigners);
        // Sixty-five instructions and sixty-five accounts.
        let mut both = many(65, 0, false);
        both[0] = many(1, 63, false).remove(0);
        assert_eq!(why(&both, plain), Invalid::TooManyInstructions);
        // Sixty-five accounts and a heap that is not one.
        assert_eq!(why(&many(1, 63, false), bad_heap), Invalid::TooManyAccounts);
        // A heap that is not one and an instruction too wide.
        let mut wide = many(1, 1, false);
        wide[0].accounts = vec![wide[0].accounts[0].clone(); 256];
        assert_eq!(why(&wide, bad_heap), Invalid::HeapSize);
        // The payer called, by an instruction of 256 accounts.
        let mut called = wide.clone();
        called[0].program_id = payer;
        assert_eq!(why(&called, plain), Invalid::PayerIsAProgram);
        // 256 accounts and 65,536 bytes of data.
        wide[0].data = vec![0; 65_536];
        assert_eq!(why(&wide, plain), Invalid::InstructionAccounts);
        // The first instruction that is wrong, not the last.
        let mut two = many(2, 1, false);
        two[0].data = vec![0; 65_536];
        two[1].accounts = vec![two[1].accounts[0].clone(); 256];
        assert_eq!(why(&two, plain), Invalid::InstructionData);
    }

    /// Each refusal in words of its own, and in the reader's for a caller
    /// whose clients know them.
    #[test]
    fn a_refusal_says_what_it_is() {
        for (why, ours, readers) in [
            (
                Invalid::TooManySigners,
                "more than 12 signatures",
                "too many signatures (max 12)",
            ),
            (
                Invalid::TooManyInstructions,
                "more than 64 instructions",
                "too many instructions (max 64)",
            ),
            (
                Invalid::TooManyAccounts,
                "more than 64 accounts",
                "too many addresses (max 64)",
            ),
            (
                Invalid::HeapSize,
                "a heap that is not a multiple of 1,024 bytes between 32 and 256 KiB",
                "heap size must be a multiple of 1024",
            ),
            (
                Invalid::PayerIsAProgram,
                "an instruction calls the payer as its program",
                "instruction account index out of bounds",
            ),
            (
                Invalid::InstructionAccounts,
                "an instruction of more than 255 accounts",
                "instruction has too many accounts (max 255)",
            ),
            (
                Invalid::InstructionData,
                "an instruction of more than 65,535 bytes of data",
                "instruction data too large (max 65535 bytes)",
            ),
        ] {
            assert_eq!(why.to_string(), ours);
            assert_eq!(why.as_the_reader_says(), readers);
        }
        assert_eq!(
            Failure::Invalid {
                version: Version::V1,
                keys: 65,
                why: Invalid::TooManyAccounts
            }
            .to_string(),
            "v1 message (65 account keys): more than 64 accounts"
        );
        assert_eq!(
            Failure::Length.to_string(),
            "a length past the sixteen bits version 0 writes"
        );
    }

    /// **Version 0 refuses the payer called as a program**, as its reader
    /// does, and nothing else of a message's shape: more accounts or more
    /// instructions than version 1 takes are written.
    #[test]
    fn version_0_refuses_the_payer_called_as_a_program() {
        let own = [ix::transfer(&SYSTEM_PROGRAM, &key(2), 1)];
        let failure = v0(&SYSTEM_PROGRAM, &own, &BLOCKHASH).unwrap_err();
        assert_eq!(
            failure,
            Failure::Invalid {
                version: Version::V0,
                keys: 2,
                why: Invalid::PayerIsAProgram
            }
        );
        assert!(!failure.is_limit());
        assert_eq!(failure.label(), "compiled message fails v0 validation");
        assert_eq!(
            failure.to_string(),
            "v0 message (2 account keys): an instruction calls the payer as its program"
        );
        // One instruction of several calls the payer, the first or the
        // last: the others' programs are not it.
        let other = ix::close_account(&key(50), &key(4), &key(5), &key(6));
        for instructions in [
            [other.clone(), own[0].clone()],
            [own[0].clone(), other.clone()],
        ] {
            assert!(matches!(
                v0(&SYSTEM_PROGRAM, &instructions, &BLOCKHASH),
                Err(Failure::Invalid {
                    why: Invalid::PayerIsAProgram,
                    ..
                })
            ));
            assert!(matches!(
                v1(
                    &SYSTEM_PROGRAM,
                    &instructions,
                    &BLOCKHASH,
                    &Config::default()
                ),
                Err(Failure::Invalid {
                    why: Invalid::PayerIsAProgram,
                    ..
                })
            ));
        }
        let later = [ix::transfer(&key(1), &key(2), 1), own[0].clone()];
        assert!(matches!(
            v0(&SYSTEM_PROGRAM, &later, &BLOCKHASH),
            Err(Failure::Invalid {
                why: Invalid::PayerIsAProgram,
                ..
            })
        ));
        // The payer named as an account is no program.
        assert!(v0(&key(2), &own, &BLOCKHASH).is_ok());
        let payer = key(1);
        assert!(v0(&payer, &many(1, 63, false), &BLOCKHASH).is_ok());
        assert!(v0(&payer, &many(65, 0, false), &BLOCKHASH).is_ok());
        assert!(v0(&payer, &many(1, 12, true), &BLOCKHASH).is_ok());
    }

    /// Version 0 writes every length in sixteen bits: data of 65,535
    /// bytes is written, one byte more is not, and neither is a matter of
    /// the limit.
    #[test]
    fn version_0_has_sixteen_bits_for_a_length() {
        let payer = key(1);
        let sized = |data: usize| Instruction {
            program_id: SYSTEM_PROGRAM,
            accounts: vec![],
            data: vec![0; data],
        };
        let longest = v0(&payer, &[sized(65_535)], &BLOCKHASH).unwrap();
        assert!(longest.bytes().len() > 65_535);
        let failure = v0(&payer, &[sized(65_536)], &BLOCKHASH).unwrap_err();
        assert_eq!(failure, Failure::Length);
        assert!(!failure.is_limit());
        assert_eq!(failure.label(), "serializer failed on a compiled message");
        let accounts = Instruction {
            program_id: SYSTEM_PROGRAM,
            accounts: vec![AccountMeta::new(key(2), false); 65_536],
            data: vec![],
        };
        assert_eq!(v0(&payer, &[accounts], &BLOCKHASH), Err(Failure::Length));
        let instructions = vec![sized(0); 65_536];
        assert_eq!(v0(&payer, &instructions, &BLOCKHASH), Err(Failure::Length));
    }

    /// A message of more accounts than an index reaches does not compile,
    /// in either version.
    #[test]
    fn a_message_that_does_not_compile_says_so() {
        let payer = key(1);
        let instructions = many(2, 255, false);
        for failure in [
            v0(&payer, &instructions, &BLOCKHASH).unwrap_err(),
            v1(&payer, &instructions, &BLOCKHASH, &Config::default()).unwrap_err(),
        ] {
            assert_eq!(failure, Failure::Compile(TooManyKeys));
            assert!(!failure.is_limit());
            assert_eq!(
                failure.label(),
                "message does not compile for this payer and instruction set"
            );
            assert_eq!(
                failure.to_string(),
                "compile message: account index overflowed during compilation"
            );
        }
    }

    /// The fee of a price on a limit is rounded up, as the chain charges
    /// it, and is a total: version 1 carries it as it is.
    #[test]
    fn a_price_on_a_limit_is_a_fee_rounded_up() {
        assert_eq!(priority_fee(0, 300_000), 0);
        assert_eq!(priority_fee(1, 1), 1);
        assert_eq!(priority_fee(1, 1_000_000), 1);
        assert_eq!(priority_fee(1, 1_000_001), 2);
        assert_eq!(priority_fee(333_333, 300_000), 100_000);
        assert_eq!(priority_fee(333_334, 300_000), 100_001);
        assert_eq!(priority_fee(u64::MAX, u32::MAX), u64::MAX);
        assert_eq!(priority_fee(u64::MAX, 1_000_000), u64::MAX);
        // One lamport is a fee, and is carried.
        assert_eq!(Config::budget(1, 1, 1).priority_fee, Some(1));
        assert_eq!(Config::budget(1, 1, 0).priority_fee, None);
        let config = Config::budget(300_000, 65_536, priority_fee(333_333, 300_000));
        assert_eq!(config.priority_fee, Some(100_000));
        assert_eq!(config.compute_unit_limit, Some(300_000));
        assert_eq!(config.loaded_accounts_data_size_limit, Some(65_536));
        assert_eq!(config.heap_size, None);
    }

    /// RFC 4648's own vectors, and the transaction as a node takes it.
    #[test]
    fn base64_is_the_standard_one() {
        for (plain, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), encoded);
        }
        assert_eq!(base64(&[0xfb, 0xff, 0xfe]), "+//+");
        // Every bit of a last byte is written, alone or with one more.
        assert_eq!(base64(&[0xff]), "/w==");
        assert_eq!(base64(&[0xff, 0xff]), "//8=");
        let tx = v0(&key(1), &[ix::transfer(&key(1), &key(2), 1)], &BLOCKHASH).unwrap();
        assert_eq!(tx.base64(), base64(tx.bytes()));
        assert!(tx.base64().starts_with("AQAAAAAA"));
    }

    /// **A compiler kept across messages writes what a new one writes**:
    /// three messages of other keys, signers and lengths, each through one
    /// compiler in turn and through a new one, both versions.
    #[test]
    fn a_compiler_kept_writes_what_a_new_one_writes() {
        let (payer, other) = (key(1), key(9));
        let messages = [
            vec![ix::transfer(&payer, &key(2), 1)],
            vec![
                ix::transfer(&other, &key(3), 5),
                ix::sync_native(&SYSTEM_PROGRAM, &key(4)),
                ix::transfer(&payer, &other, 7),
            ],
            vec![],
            // An account at another place than in the message before.
            vec![ix::transfer(&payer, &key(5), 1)],
            vec![
                ix::transfer(&payer, &key(3), 1),
                ix::sync_native(&key(5), &key(4)),
            ],
        ];
        let config = Config::budget(200_000, 100_000, 5);
        let mut kept = Compiler::new();
        for _ in 0..2 {
            for instructions in &messages {
                assert_eq!(
                    v1_with(&mut kept, &payer, instructions, &BLOCKHASH, &config),
                    v1(&payer, instructions, &BLOCKHASH, &config)
                );
                assert_eq!(
                    v0_with(&mut kept, &payer, instructions, &BLOCKHASH),
                    v0(&payer, instructions, &BLOCKHASH)
                );
            }
        }
    }
}
