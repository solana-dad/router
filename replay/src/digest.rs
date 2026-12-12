//! **The store digest**: what a store holds, one line an address, and one
//! hash of every line that does not hash the slot.
//!
//! Two stores that hold the same accounts hold them at slots of their
//! own: one wrote an account from the feed at the slot that wrote it, the
//! other read it from the node at a later slot, or loaded it from a
//! snapshot. Their digests are equal; their lines still say each slot, to
//! show where they part. A line is:
//!
//! - **data**: an account by its owner and bytes, its lamports beside;
//! - **vault**: a token account by its mint, wallet and amount, which is
//!   all a store knows of one it holds from a balance; beside, where held,
//!   its lamports and the hash of all its bytes (its state, frozen or not,
//!   its delegate, its extensions);
//! - **absent**: an account known not to be on chain.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use dad_source::Read;
use dad_token::account;
use dad_venue::{Account, Address};
use dad_wire::pda::sha256v;

/// What a line holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    Data,
    Vault,
    Absent,
}

impl Class {
    /// Its word, as a line says it.
    pub fn word(self) -> &'static str {
        match self {
            Class::Data => "data",
            Class::Vault => "vault",
            Class::Absent => "absent",
        }
    }

    fn byte(self) -> u8 {
        match self {
            Class::Data => 0,
            Class::Vault => 1,
            Class::Absent => 2,
        }
    }
}

/// One address of a store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub key: Address,
    /// The slot the store holds it at: said, never hashed.
    pub slot: u64,
    pub class: Class,
    /// The hash of what the class reads of it.
    pub hash: [u8; 32],
    pub lamports: Option<u64>,
    /// A vault's every byte with its owner, where held: what its mint,
    /// wallet and amount do not say.
    pub bytes: Option<[u8; 32]>,
}

impl Line {
    /// Whether two lines hold the same, whatever their slots, and their
    /// lamports and a vault's bytes where only one holds them.
    pub fn same(&self, other: &Line) -> bool {
        fn agree<T: PartialEq>(a: &Option<T>, b: &Option<T>) -> bool {
            a.is_none() || b.is_none() || a == b
        }
        (self.key, self.class, self.hash) == (other.key, other.class, other.hash)
            && agree(&self.lamports, &other.lamports)
            && agree(&self.bytes, &other.bytes)
    }
}

/// What a store holds, by address.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Digest {
    lines: BTreeMap<Address, Line>,
}

fn vault_hash(mint: &Address, wallet: &Address, amount: u64) -> [u8; 32] {
    sha256v(&[mint.as_array(), wallet.as_array(), &amount.to_le_bytes()])
}

impl Digest {
    pub fn new() -> Digest {
        Digest::default()
    }

    fn line(&mut self, line: Line) {
        self.lines.insert(line.key, line);
    }

    /// The account `key` held at `slot`: a token account as a vault, any
    /// other by its owner and bytes. The later line of a key replaces.
    pub fn account(&mut self, key: Address, slot: u64, a: &Account) {
        let all = sha256v(&[a.owner.as_array(), &a.data]);
        let (class, hash, bytes) = match account::decode(&a.data, &a.owner) {
            Some(t) => (
                Class::Vault,
                vault_hash(&t.mint, &t.owner, t.amount),
                Some(all),
            ),
            None => (Class::Data, all, None),
        };
        self.line(Line {
            key,
            slot,
            class,
            hash,
            lamports: Some(a.lamports),
            bytes,
        });
    }

    /// A vault held from a balance alone: no bytes and no lamports.
    pub fn vault(
        &mut self,
        key: Address,
        slot: u64,
        mint: &Address,
        wallet: &Address,
        amount: u64,
    ) {
        self.line(Line {
            key,
            slot,
            class: Class::Vault,
            hash: vault_hash(mint, wallet, amount),
            lamports: None,
            bytes: None,
        });
    }

    /// An account known not to be on chain at `slot`.
    pub fn absent(&mut self, key: Address, slot: u64) {
        self.line(Line {
            key,
            slot,
            class: Class::Absent,
            hash: [0; 32],
            lamports: None,
            bytes: None,
        });
    }

    /// Accounts as a reader answered them.
    pub fn reads<'r>(&mut self, reads: impl IntoIterator<Item = &'r Read>) {
        for r in reads {
            match &r.account {
                Some(a) => self.account(r.key, r.slot, a),
                None => self.absent(r.key, r.slot),
            }
        }
    }

    /// Its lines, by address.
    pub fn lines(&self) -> impl Iterator<Item = &Line> {
        self.lines.values()
    }

    /// One hash of every line, by address: its key, class, hash, and its
    /// lamports and a vault's bytes as held, never its slot. Two stores of
    /// which one holds no lamports or bytes are compared by
    /// [`Digest::differs`].
    pub fn hash(&self) -> [u8; 32] {
        let mut h = sha256v(&[b"dad-router store digest 1"]);
        for line in self.lines.values() {
            let lamports = match line.lamports {
                None => [0; 9],
                Some(l) => {
                    let mut b = [1; 9];
                    b[1..].copy_from_slice(&l.to_le_bytes());
                    b
                }
            };
            let (held, bytes) = line.bytes.map_or(([0], [0; 32]), |b| ([1], b));
            h = sha256v(&[
                &h,
                line.key.as_array(),
                &[line.class.byte()],
                &line.hash,
                &lamports,
                &held,
                &bytes,
            ]);
        }
        h
    }

    /// Its lines as text, one an address: `address slot class hash`, the
    /// lamports after where held.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for l in self.lines.values() {
            let _ = write!(out, "{} {} {} ", l.key, l.slot, l.class.word());
            for b in l.hash {
                let _ = write!(out, "{b:02x}");
            }
            if let Some(lamports) = l.lamports {
                let _ = write!(out, " {lamports}");
            }
            out.push('\n');
        }
        out
    }

    /// The addresses whose lines differ, slots aside and lamports or a
    /// vault's bytes where one holds none, or that one of the two holds
    /// alone.
    pub fn differs(&self, other: &Digest) -> Vec<Address> {
        let mut keys: Vec<Address> = self
            .lines
            .values()
            .filter(|l| other.lines.get(&l.key).is_none_or(|o| !l.same(o)))
            .map(|l| l.key)
            .collect();
        keys.extend(other.lines.keys().filter(|k| !self.lines.contains_key(k)));
        keys.sort();
        keys
    }
}
