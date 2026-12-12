//! **A transaction as the chain ran it**, borrowed from whoever read it: a
//! feed's frame, a node's answer, the bench's run, a recorded file
//! ([`crate::TxBuf`]). The caller builds it; this crate reads no wire
//! format.
//!
//! Accounts are named by their place among [`Tx::keys`], as the message
//! names them, and calls by their place in the order they ran
//! ([`CallAt`]). [`Tx::check`] says whether the parts agree with each
//! other; nothing is read from a transaction they do not.

use solana_address::Address;

/// **Where a call is**: the top-level instruction it is under, and its
/// place among that instruction's inner calls, `None` for the instruction
/// itself. The chain numbers them so: the third inner call of the second
/// instruction is `(1, Some(2))`. In the order of the fields, positions
/// sort as the calls ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CallAt {
    pub outer: u16,
    pub inner: Option<u16>,
}

impl CallAt {
    /// The top-level instruction `outer`.
    pub const fn top(outer: u16) -> CallAt {
        CallAt { outer, inner: None }
    }

    /// The inner call `inner` of the top-level instruction `outer`.
    pub const fn inner(outer: u16, inner: u16) -> CallAt {
        CallAt {
            outer,
            inner: Some(inner),
        }
    }
}

/// **One call**: a top-level instruction, or one a program made while it
/// ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Call<'a> {
    /// The program, by its place among the keys.
    pub program: u8,
    /// The accounts it names, by their places among the keys.
    pub accounts: &'a [u8],
    pub data: &'a [u8],
    pub outer: u16,
    pub inner: Option<u16>,
    /// How deep the call ran: 1 for a top-level instruction, 2 for a call
    /// it made, and so on. `None` where the source does not say.
    pub height: Option<u8>,
}

impl Call<'_> {
    pub const fn at(&self) -> CallAt {
        CallAt {
            outer: self.outer,
            inner: self.inner,
        }
    }
}

/// **What the message says of its keys**: how many sign, how many of
/// those and of the others are read-only, and how many each lookup part
/// loads. The keys are the message's own (the static ones), then those
/// loaded writable, then those loaded read-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Header {
    pub signers: u8,
    pub readonly_signed: u8,
    pub readonly_unsigned: u8,
    pub loaded_writable: u8,
    pub loaded_readonly: u8,
}

impl Header {
    /// How many of `keys` keys are the message's own, or `None` where it
    /// loads more than there are.
    pub const fn static_keys(&self, keys: usize) -> Option<usize> {
        keys.checked_sub(self.loaded_writable as usize + self.loaded_readonly as usize)
    }

    /// Whether the key at `index` signed.
    pub const fn is_signer(&self, index: usize) -> bool {
        index < self.signers as usize
    }

    /// Whether the key at `index` of `keys` keys is writable.
    pub fn is_writable(&self, index: usize, keys: usize) -> bool {
        let Some(own) = self.static_keys(keys) else {
            return false;
        };
        let signers = self.signers as usize;
        if index < signers {
            index < signers.saturating_sub(self.readonly_signed as usize)
        } else if index < own {
            index < own.saturating_sub(self.readonly_unsigned as usize)
        } else {
            index < own + self.loaded_writable as usize
        }
    }
}

/// **The lamports of every key**, before and after, in the order of the
/// keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lamports<'a> {
    pub before: &'a [u64],
    pub after: &'a [u64],
}

/// **A token account the transaction names**, as the node reports it: its
/// mint, its owner, its program and decimals, and its amount before and
/// after. An amount is `None` where the account was not one at that time:
/// opened by the transaction (before), or closed by it (after). The owner
/// is the one after, or before for an account it closed; a source that
/// does not report owners or programs says `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenBalance {
    /// The account, by its place among the keys.
    pub account: u8,
    pub mint: Address,
    pub owner: Option<Address>,
    pub program: Option<Address>,
    pub decimals: u8,
    pub before: Option<u64>,
    pub after: Option<u64>,
}

/// **A transaction as the chain ran it.**
#[derive(Debug, Clone, Copy)]
pub struct Tx<'a> {
    pub signature: &'a [u8; 64],
    pub slot: u64,
    /// Its place in its block.
    pub index: u32,
    pub block_time: Option<i64>,
    /// Whether it succeeded. A failed transaction moved nothing but its
    /// fee: no transfer of it is read and no decoder is called on it.
    pub ok: bool,
    /// The fee it paid, in lamports.
    pub fee: u64,
    pub compute_units: Option<u64>,
    /// The static keys, then those loaded writable, then those loaded
    /// read-only.
    pub keys: &'a [Address],
    pub header: Header,
    /// Every call, in the order they ran: each top-level instruction, then
    /// the calls made under it.
    pub calls: &'a [Call<'a>],
    /// The lines the programs logged. `None` where the source has none.
    pub logs: Option<&'a [&'a str]>,
    /// `None` where the source has none.
    pub lamports: Option<Lamports<'a>>,
    /// One entry an account at most. `None` where the source has none.
    pub tokens: Option<&'a [TokenBalance]>,
}

/// **Why the parts of a transaction do not agree**, and so nothing of it
/// is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Malformed {
    /// More keys than a one-byte place can name.
    Keys,
    /// The header counts more keys of a kind than there are.
    Header,
    /// A call out of order (top-level instructions from 0 in turn, each
    /// followed by its inner calls from 0 in turn), or naming a program or
    /// an account past the keys.
    Calls,
    /// Lamports for another number of accounts than there are keys.
    Lamports,
    /// A token balance of an account past the keys, or two of one account.
    Tokens,
}

impl Malformed {
    /// A fixed word for each, for a label or a log line.
    pub const fn label(self) -> &'static str {
        match self {
            Malformed::Keys => "keys",
            Malformed::Header => "header",
            Malformed::Calls => "calls",
            Malformed::Lamports => "lamports",
            Malformed::Tokens => "tokens",
        }
    }
}

impl std::fmt::Display for Malformed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the transaction's {} do not agree", self.label())
    }
}

impl std::error::Error for Malformed {}

/// The most keys a transaction can name: a place is one byte.
pub const MAX_KEYS: usize = 256;

impl<'a> Tx<'a> {
    /// The key at `index`.
    pub fn key(&self, index: u8) -> Option<&'a Address> {
        self.keys.get(index as usize)
    }

    /// The fee payer: the first key.
    pub fn payer(&self) -> Option<&'a Address> {
        self.keys.first()
    }

    /// **Whether the parts agree**: the keys fit their places, the header
    /// counts what there is, the calls come in the order they ran and
    /// name only keys there are, and the lamports and balances are of
    /// those keys.
    pub fn check(&self) -> Result<(), Malformed> {
        let keys = self.keys.len();
        if keys > MAX_KEYS {
            return Err(Malformed::Keys);
        }
        let h = &self.header;
        let own = h.static_keys(keys).ok_or(Malformed::Header)?;
        if h.signers as usize > own
            || h.readonly_signed > h.signers
            || h.readonly_unsigned as usize > own - h.signers as usize
        {
            return Err(Malformed::Header);
        }
        let mut previous: Option<CallAt> = None;
        for call in self.calls {
            let follows = match (previous, call.inner) {
                (None, None) => call.outer == 0,
                (Some(p), None) => Some(call.outer) == p.outer.checked_add(1),
                (Some(p), Some(i)) => {
                    p.outer == call.outer
                        && match p.inner {
                            None => i == 0,
                            Some(j) => Some(i) == j.checked_add(1),
                        }
                }
                (None, Some(_)) => false,
            };
            let named = (call.program as usize) < keys
                && call.accounts.iter().all(|&a| (a as usize) < keys);
            if !follows || !named {
                return Err(Malformed::Calls);
            }
            previous = Some(call.at());
        }
        if let Some(l) = self.lamports {
            if l.before.len() != keys || l.after.len() != keys {
                return Err(Malformed::Lamports);
            }
        }
        if let Some(tokens) = self.tokens {
            let mut seen = [0u64; MAX_KEYS / 64];
            for b in tokens {
                let at = b.account as usize;
                let bit = 1u64 << (at % 64);
                if at >= keys || seen[at / 64] & bit != 0 {
                    return Err(Malformed::Tokens);
                }
                seen[at / 64] |= bit;
            }
        }
        Ok(())
    }
}
