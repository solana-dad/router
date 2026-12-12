//! **`POST /tx/v1`, as a pure function**: a caller's own instructions put
//! in an unsigned version 1 transaction, as they are.
//!
//! It signs nothing, sends nothing, routes nothing and decides nothing:
//! the instructions are not looked into, reordered or added to, and what
//! comes in is what is serialized. No state of the router is read, so it
//! is answered whether or not the router is ready.
//!
//! # What is checked, in the order the router has always checked it
//!
//! 1. `payer` is an address; `instructions` is not empty; each
//!    instruction's `programId` and accounts are addresses, and its `data`
//!    is **standard** base64, padded as it is written (an URL-safe
//!    spelling is other bytes, and is refused rather than read as them);
//!    `blockhash` is an address's 32 bytes, in base58: each a 400
//!    (`bad_address`, `no_instructions`, `bad_data`), the field named;
//! 2. **both limits are given and more than nothing**:
//!    `config.computeUnitLimit` and `config.loadedAccountsDataSizeLimit`.
//!    A limit left out of a version 1 message is zero to the runtime, and
//!    a transaction with no compute or no loaded bytes cannot run: 400
//!    `missing_budget`. The priority fee (a total in lamports) and the
//!    heap are the caller's to give or not;
//! 3. at most 64 instructions and 64 distinct keys, the payer counted:
//!    else 413 `wire_limit`;
//! 4. the message as the version's reader holds it (12 signers, the payer
//!    called as no program, a heap the runtime takes): else 400
//!    `invalid_message`, the reader's word;
//! 5. at most 4,096 bytes: else 413 `wire_limit`.
//!
//! **A limit refuses, it never cuts**: past one, no transaction is
//! answered, and the refusal names the limit. A transaction cut to fit,
//! or served in another version because it fits there, is another
//! transaction than the one asked for, which its signer could not see
//! before the balances moved.
//!
//! The answer is `swapTransaction` (standard base64, the name
//! `/swap-instructions` gives it), `txVersion` `v1`, its `bytes` and its
//! `instructions`.

use dad_tx::wire::{self, Config, MAX_INSTRUCTIONS_V1, MAX_KEYS};
use dad_venue::{AccountMeta, Address, Instruction};

use crate::codes::Code;
use crate::parse::{self, echoed, Refused};
use crate::shapes::{InstructionJson, TxV1Answer, TxV1Request};

/// **A `/tx/v1` body, read as its shape**, or the 400 it is refused with.
pub fn read(body: &[u8]) -> Result<TxV1Request, Refused> {
    parse::from_body(body)
}

/// **The unsigned transaction a `/tx/v1` request asks for**, or what it is
/// refused with: see the [module](self) for the checks, in order.
pub fn answer(req: &TxV1Request) -> Result<TxV1Answer, Refused> {
    let payer = address(&req.payer, "payer")?;
    let count = req.instructions.len();
    let instructions = instructions(&req.instructions)?;
    let blockhash = address(&req.blockhash, "blockhash")?;
    let config = &req.config;
    if config.compute_unit_limit.unwrap_or(0) == 0
        || config.loaded_accounts_data_size_limit.unwrap_or(0) == 0
    {
        return Err(Refused::new(Code::MissingBudget, ""));
    }
    let keys = dad_tx::message::keys(&payer, &instructions);
    if keys > MAX_KEYS || count > MAX_INSTRUCTIONS_V1 {
        return Err(Refused::new(
            Code::TxWireLimit,
            format!(
                "{count} instructions naming {keys} distinct keys: a v1 message carries at most \
                 {MAX_INSTRUCTIONS_V1} instructions and {MAX_KEYS} keys \u{2014} split them; nothing \
                 was truncated"
            ),
        ));
    }
    let config = Config {
        priority_fee: config.priority_fee_lamports,
        compute_unit_limit: config.compute_unit_limit,
        loaded_accounts_data_size_limit: config.loaded_accounts_data_size_limit,
        heap_size: config.heap_size,
    };
    let unsigned = wire::v1(&payer, &instructions, &blockhash.to_bytes(), &config)
        .and_then(wire::Unsigned::within_limit)
        .map_err(|failure| {
            if failure.is_limit() {
                Refused::new(
                    Code::TxWireLimit,
                    format!(
                        "{count} instructions do not fit the {}-byte v1 wire \u{2014} split them; \
                         nothing was truncated",
                        wire::MAX_BYTES_V1
                    ),
                )
            } else {
                Refused::new(
                    Code::InvalidMessage,
                    format!("could not serialize: {}", failure.label()),
                )
            }
        })?;
    Ok(TxV1Answer {
        swap_transaction: unsigned.base64(),
        tx_version: "v1".to_string(),
        bytes: unsigned.bytes().len() as u64,
        instructions: count as u64,
    })
}

/// `text` as an address, or `<field>: not a base58 address: <text>`.
fn address(text: &str, field: &str) -> Result<Address, Refused> {
    text.parse::<Address>().map_err(|_| {
        Refused::new(
            Code::BadAddress,
            format!("{field}: not a base58 address: {}", echoed(text)),
        )
    })
}

/// **The instructions as they were sent**: none is a refusal, not an empty
/// transaction; each account keeps both its switches as written.
fn instructions(list: &[InstructionJson]) -> Result<Vec<Instruction>, Refused> {
    if list.is_empty() {
        return Err(Refused::new(Code::NoInstructions, ""));
    }
    let mut out = Vec::with_capacity(list.len());
    for (i, ix) in list.iter().enumerate() {
        let program_id = address(&ix.program_id, &format!("instructions[{i}].programId"))?;
        let mut accounts = Vec::with_capacity(ix.accounts.len());
        for (j, account) in ix.accounts.iter().enumerate() {
            let pubkey = address(
                &account.pubkey,
                &format!("instructions[{i}].accounts[{j}].pubkey"),
            )?;
            accounts.push(if account.is_writable {
                AccountMeta::new(pubkey, account.is_signer)
            } else {
                AccountMeta::new_readonly(pubkey, account.is_signer)
            });
        }
        let data = standard_base64(&ix.data).ok_or_else(|| {
            Refused::new(
                Code::BadData,
                format!("instructions[{i}].data: not standard base64"),
            )
        })?;
        out.push(Instruction {
            program_id,
            accounts,
            data,
        });
    }
    Ok(out)
}

/// **Standard base64, read only as it is written**: the standard alphabet,
/// padded to a multiple of four with `=` only at the end, and no bit set
/// past the last byte. Anything else, an URL-safe character among it, is
/// not read: the same bytes have one spelling, and an instruction whose
/// data was misread is a transaction that does something else.
pub fn standard_base64(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(u32::from(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        }))
    };
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let groups = bytes.len() / 4;
    let mut out = Vec::with_capacity(groups * 3);
    for (at, chunk) in bytes.chunks(4).enumerate() {
        // `xx==` is one byte, `xxx=` two; padding only in the last group.
        let padding = chunk.iter().rev().take_while(|c| **c == b'=').count();
        if padding > 2 || (padding > 0 && at + 1 != groups) {
            return None;
        }
        let mut group = 0u32;
        for (place, c) in chunk[..4 - padding].iter().enumerate() {
            group |= value(*c)? << (18 - 6 * place);
        }
        let kept = 3 - padding;
        // The bits past the bytes kept are zero in the one spelling.
        if group & ((1u32 << (8 * (3 - kept))) - 1) != 0 {
            return None;
        }
        out.extend_from_slice(&group.to_be_bytes()[1..=kept]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The standard alphabet, padded, comes back; an URL-safe spelling, a
    /// missing or misplaced padding, and a set bit past the bytes do not.
    #[test]
    fn standard_base64_reads_only_its_one_spelling() {
        for n in 0..40usize {
            let bytes: Vec<u8> = (0..n).map(|i| (i * 53 + 7) as u8).collect();
            assert_eq!(standard_base64(&wire::base64(&bytes)).unwrap(), bytes);
        }
        assert_eq!(standard_base64("+/8=").unwrap(), [0xfb, 0xff]);
        assert_eq!(standard_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(standard_base64("").unwrap(), b"");
        for text in [
            "-_-_",
            "-_8=",
            "aGVsbG8",
            "aGVsbG9=",
            "aGVsbA=x",
            "a===",
            "ab=c",
            "aGVs=G8=",
            "aGVs bG8=",
            "====",
        ] {
            assert!(standard_base64(text).is_none(), "{text}");
        }
    }
}
