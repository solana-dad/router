//! **A transaction's message, compiled**: the accounts its instructions
//! name, each once and in the order the chain reads them, and the
//! instructions with every account as its index.
//!
//! The groups are the chain's rule, not a choice: the payer first, then
//! the other signers that are written to, the signers that are only read,
//! the accounts written to, the accounts only read. Inside a group the
//! chain asks for no order; the addresses are in the order of their bytes,
//! as the Solana SDK compiles them, so that the same instructions are the
//! same message whoever compiles them.

use std::cmp::Ordering;

use solana_address::Address;
use solana_instruction::Instruction;

/// How many of a message's accounts sign, and which are only read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// The accounts that sign: the first ones.
    pub signers: u8,
    /// Of those, the last ones are only read.
    pub readonly_signers: u8,
    /// Of the accounts that do not sign, the last ones are only read.
    pub readonly_others: u8,
}

/// An instruction with its program and its accounts as indexes into the
/// message's accounts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledInstruction {
    pub program: u8,
    pub accounts: Vec<u8>,
    pub data: Vec<u8>,
}

/// A message, compiled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub header: Header,
    /// Every account, once, the payer first.
    pub keys: Vec<Address>,
    pub instructions: Vec<CompiledInstruction>,
}

/// The message names more accounts than an index of one byte reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooManyKeys;

impl std::fmt::Display for TooManyKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("account index overflowed during compilation")
    }
}

impl std::error::Error for TooManyKeys {}

/// **A message compiled into buffers a caller keeps**: the roles of its
/// accounts, its keys in the chain's order, and each key's index, found
/// by its bytes. A caller that compiles many messages keeps one, and
/// compiling allocates nothing once its buffers have grown.
///
/// It is the one compiler of this crate: [`Message::compile`], [`keys`],
/// [`signers`] and the transactions of [`crate::wire`] are read off it.
/// **The order of two addresses' bytes**, the order of `Address` itself,
/// compared a word at a time, high bytes first: the keys of a message are
/// sorted and searched in it, where comparing them as byte strings is a
/// call for each pair.
#[inline]
pub(crate) fn by_bytes(a: &Address, b: &Address) -> Ordering {
    let (a, b) = (a.as_array(), b.as_array());
    for at in [0, 8, 16, 24] {
        let word = |key: &[u8; 32]| {
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(&key[at..at + 8]);
            u64::from_be_bytes(bytes)
        };
        match word(a).cmp(&word(b)) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    Ordering::Equal
}

#[derive(Debug, Clone, Default)]
pub struct Compiler {
    /// Every account named, once, in the order of its bytes, with whether
    /// it signs and whether it is written to; the payer among them.
    roles: Vec<(Address, bool, bool)>,
    /// The keys in the chain's order, the payer first.
    keys: Vec<Address>,
    /// Each key and its index, in the order of the keys' bytes.
    index: Vec<(Address, u8)>,
}

impl Compiler {
    pub fn new() -> Compiler {
        Compiler::default()
    }

    /// **Whether each account signs and whether it is written to**, over
    /// every instruction that names it: the most any instruction gives. A
    /// program is named by being called. The payer signs and pays,
    /// whatever the instructions say of it.
    fn roles(&mut self, payer: &Address, instructions: &[Instruction]) {
        let roles = &mut self.roles;
        roles.clear();
        roles.reserve(
            1 + instructions
                .iter()
                .map(|ix| 1 + ix.accounts.len())
                .sum::<usize>(),
        );
        roles.push((*payer, true, true));
        for ix in instructions {
            roles.push((ix.program_id, false, false));
            for meta in &ix.accounts {
                roles.push((meta.pubkey, meta.is_signer, meta.is_writable));
            }
        }
        roles.sort_unstable_by(|a, b| by_bytes(&a.0, &b.0));
        roles.dedup_by(|later, kept| {
            if later.0 != kept.0 {
                return false;
            }
            kept.1 |= later.1;
            kept.2 |= later.2;
            true
        });
        if let Ok(at) = roles.binary_search_by(|role| by_bytes(&role.0, payer)) {
            roles[at] = (*payer, true, true);
        }
    }

    /// **The message of `instructions` paid by `payer`**, into the
    /// buffers: its header, then its keys ([`Compiler::keys`]) and each
    /// one's index ([`Compiler::index_of`]).
    pub fn compile(
        &mut self,
        payer: &Address,
        instructions: &[Instruction],
    ) -> Result<Header, TooManyKeys> {
        self.roles(payer, instructions);
        let roles = &self.roles;
        let count = |signs: bool, written: bool| {
            roles
                .iter()
                .filter(|(key, s, w)| key != payer && (*s, *w) == (signs, written))
                .count()
        };
        let signers = 1 + count(true, true) + count(true, false);
        let header = Header {
            signers: u8::try_from(signers).map_err(|_| TooManyKeys)?,
            readonly_signers: u8::try_from(count(true, false)).map_err(|_| TooManyKeys)?,
            readonly_others: u8::try_from(count(false, false)).map_err(|_| TooManyKeys)?,
        };
        self.keys.clear();
        self.keys.reserve(roles.len());
        self.keys.push(*payer);
        for group in [(true, true), (true, false), (false, true), (false, false)] {
            self.keys.extend(
                roles
                    .iter()
                    .filter(|(key, s, w)| key != payer && (*s, *w) == group)
                    .map(|(key, ..)| *key),
            );
        }
        self.index.clear();
        self.index.reserve(self.keys.len());
        for (at, key) in self.keys.iter().enumerate() {
            self.index
                .push((*key, u8::try_from(at).map_err(|_| TooManyKeys)?));
        }
        self.index.sort_unstable_by(|a, b| by_bytes(&a.0, &b.0));
        Ok(header)
    }

    /// The keys of the message last compiled, the payer first.
    pub fn keys(&self) -> &[Address] {
        &self.keys
    }

    /// The index of `key` in the message last compiled.
    pub fn index_of(&self, key: &Address) -> Option<u8> {
        self.index
            .binary_search_by(|(k, _)| by_bytes(k, key))
            .ok()
            .and_then(|at| self.index.get(at))
            .map(|(_, at)| *at)
    }
}

impl Message {
    /// The message of `instructions` paid by `payer`.
    pub fn compile(payer: &Address, instructions: &[Instruction]) -> Result<Message, TooManyKeys> {
        let mut compiler = Compiler::new();
        let header = compiler.compile(payer, instructions)?;
        // Every key an instruction names was compiled above.
        let at = |key: &Address| compiler.index_of(key).ok_or(TooManyKeys);
        let instructions = instructions
            .iter()
            .map(|ix| {
                Ok(CompiledInstruction {
                    program: at(&ix.program_id)?,
                    accounts: ix
                        .accounts
                        .iter()
                        .map(|meta| at(&meta.pubkey))
                        .collect::<Result<_, _>>()?,
                    data: ix.data.clone(),
                })
            })
            .collect::<Result<_, TooManyKeys>>()?;
        Ok(Message {
            header,
            keys: compiler.keys,
            instructions,
        })
    }

    /// The accounts that sign, in the order of their signatures.
    pub fn signers(&self) -> &[Address] {
        &self.keys[..usize::from(self.header.signers).min(self.keys.len())]
    }
}

/// **The accounts the message of `instructions` names**, each once: the
/// payer, every program and every account. The chain caps this number, not
/// the accounts of each instruction added up.
pub fn keys(payer: &Address, instructions: &[Instruction]) -> usize {
    let mut compiler = Compiler::new();
    compiler.roles(payer, instructions);
    compiler.roles.len()
}

/// **The signatures the message of `instructions` needs**: the payer's and
/// one for every other account an instruction names as a signer. The base
/// fee is paid on this number.
pub fn signers(payer: &Address, instructions: &[Instruction]) -> usize {
    let mut compiler = Compiler::new();
    compiler.roles(payer, instructions);
    compiler.roles.iter().filter(|(_, signs, _)| *signs).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use solana_instruction::AccountMeta;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// **Addresses compared a word at a time are in the order of their
    /// bytes**: every pair of a set that differs in each byte alone, at
    /// both ends of a byte and between, and pairs drawn.
    #[test]
    fn addresses_are_compared_in_the_order_of_their_bytes() {
        let mut keys = vec![Address::new_from_array([0; 32]), key(255)];
        for at in 0..32 {
            for value in [1u8, 127, 128, 254, 255] {
                let mut bytes = [7u8; 32];
                bytes[at] = value;
                keys.push(Address::new_from_array(bytes));
            }
        }
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..2_000 {
            let mut bytes = [0u8; 32];
            for byte in &mut bytes {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                // Few values, so that long common heads come often.
                *byte = (state % 3) as u8;
            }
            keys.push(Address::new_from_array(bytes));
        }
        for a in &keys {
            for b in &keys {
                assert_eq!(by_bytes(a, b), a.cmp(b), "{a} {b}");
            }
        }
    }

    fn ix(program: u8, accounts: &[(u8, bool, bool)], data: &[u8]) -> Instruction {
        Instruction {
            program_id: key(program),
            accounts: accounts
                .iter()
                .map(|(k, signs, written)| AccountMeta {
                    pubkey: key(*k),
                    is_signer: *signs,
                    is_writable: *written,
                })
                .collect(),
            data: data.to_vec(),
        }
    }

    /// The payer, the signers written to, the signers read, the accounts
    /// written to, the accounts read: each group in the order of its
    /// bytes, whatever order the instructions name them in.
    #[test]
    fn the_accounts_are_in_the_chains_order() {
        let instructions = [
            ix(
                90,
                &[
                    (40, false, false),
                    (30, false, true),
                    (20, true, false),
                    (10, true, true),
                    (50, false, false),
                ],
                &[1, 2],
            ),
            // The same accounts again, and two more: an account is written
            // to and signs if any instruction says so.
            ix(
                80,
                &[
                    (40, false, true),
                    (50, true, false),
                    (11, true, true),
                    (60, false, false),
                ],
                &[],
            ),
        ];
        let payer = key(70);
        let message = Message::compile(&payer, &instructions).unwrap();
        assert_eq!(
            message.keys,
            [70, 10, 11, 20, 50, 30, 40, 60, 80, 90].map(key).to_vec()
        );
        assert_eq!(
            message.header,
            Header {
                signers: 5,
                readonly_signers: 2,
                readonly_others: 3
            }
        );
        assert_eq!(message.signers(), [70, 10, 11, 20, 50].map(key));
        assert_eq!(
            message.instructions,
            vec![
                CompiledInstruction {
                    program: 9,
                    accounts: vec![6, 5, 3, 1, 4],
                    data: vec![1, 2]
                },
                CompiledInstruction {
                    program: 8,
                    accounts: vec![6, 4, 2, 7],
                    data: vec![]
                },
            ]
        );
        assert_eq!(keys(&payer, &instructions), 10);
        assert_eq!(signers(&payer, &instructions), 5);
    }

    /// **An account signs, and is written to, if any instruction says
    /// so**, whichever comes first; and a program an instruction writes to
    /// is written to, also when another one calls it.
    #[test]
    fn a_role_is_the_most_any_instruction_gives() {
        let payer = key(1);
        // 30 signs and is written to in the first instruction, and is
        // named plain in the second; 40 the other way round.
        let first_then_plain = [
            ix(90, &[(30, true, true), (40, false, false)], &[]),
            ix(90, &[(30, false, false), (40, true, true)], &[]),
        ];
        let message = Message::compile(&payer, &first_then_plain).unwrap();
        assert_eq!(message.keys, [1, 30, 40, 90].map(key).to_vec());
        assert_eq!(
            message.header,
            Header {
                signers: 3,
                readonly_signers: 0,
                readonly_others: 1
            }
        );
        assert_eq!(signers(&payer, &first_then_plain), 3);
        // The program 91 is written to by the first instruction and called
        // by the second: it stays among the accounts written to.
        let written_and_called = [ix(90, &[(91, false, true)], &[]), ix(91, &[], &[])];
        let message = Message::compile(&payer, &written_and_called).unwrap();
        assert_eq!(message.keys, [1, 91, 90].map(key).to_vec());
        assert_eq!(message.header.readonly_others, 1);
        assert_eq!(message.instructions[1].program, 1);
    }

    /// The payer is first, signs and is written to, also when an
    /// instruction names it as an account that is only read, and also
    /// when no instruction names it.
    #[test]
    fn the_payer_comes_first_whatever_the_instructions_say_of_it() {
        let named = [ix(9, &[(5, false, false), (1, false, false)], &[])];
        let message = Message::compile(&key(5), &named).unwrap();
        assert_eq!(message.keys, [5, 1, 9].map(key).to_vec());
        assert_eq!(
            message.header,
            Header {
                signers: 1,
                readonly_signers: 0,
                readonly_others: 2
            }
        );
        let unnamed = Message::compile(&key(200), &named).unwrap();
        assert_eq!(unnamed.keys, [200, 1, 5, 9].map(key).to_vec());
        assert_eq!(
            (keys(&key(200), &named), signers(&key(200), &named)),
            (4, 1)
        );
        // No instruction at all: the payer alone.
        let empty = Message::compile(&key(5), &[]).unwrap();
        assert_eq!((empty.keys, empty.instructions), (vec![key(5)], vec![]));
        assert_eq!((keys(&key(5), &[]), signers(&key(5), &[])), (1, 1));
    }

    fn wide(n: u16) -> Address {
        let mut bytes = [0u8; 32];
        bytes[..2].copy_from_slice(&n.to_be_bytes());
        bytes[31] = 1;
        Address::new_from_array(bytes)
    }

    /// An index is one byte: 256 accounts compile, 257 do not; and no more
    /// than 255 of them sign.
    #[test]
    fn a_message_indexes_two_hundred_and_fifty_six_accounts() {
        let many = |accounts: u16, signs: bool| Instruction {
            program_id: wide(0),
            accounts: (1..=accounts)
                .map(|n| AccountMeta {
                    pubkey: wide(n),
                    is_signer: signs,
                    is_writable: false,
                })
                .collect(),
            data: vec![],
        };
        let payer = wide(60_000);
        // The payer, the program and 254 accounts.
        let full = Message::compile(&payer, &[many(254, false)]).unwrap();
        assert_eq!(full.keys.len(), 256);
        assert_eq!(full.instructions[0].program, 1);
        assert_eq!(full.instructions[0].accounts[253], 255);
        assert_eq!(
            Message::compile(&payer, &[many(255, false)]),
            Err(TooManyKeys)
        );
        // The payer and 254 more signers are 255 signatures; one more is
        // past the header's byte.
        let signed = Message::compile(&payer, &[many(254, true)]).unwrap();
        assert_eq!(signed.header.signers, 255);
        assert_eq!(signed.header.readonly_signers, 254);
        assert_eq!(
            Message::compile(&payer, &[many(255, true)]),
            Err(TooManyKeys)
        );
        assert_eq!(
            TooManyKeys.to_string(),
            "account index overflowed during compilation"
        );
    }
}
