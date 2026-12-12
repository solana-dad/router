//! **Made-up accounts**: a chain a test holds, addresses, mints and token
//! accounts, written byte for byte as the token programs lay them out.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::fee::TransferFeeConfig;
use dad_venue::{Account, Accounts, Address, Held};

/// **A made-up address**: the first 32 bytes of `label`, then zeros. Two
/// labels that share their first 32 bytes are one address, and the label
/// of no byte is the System program's.
pub const fn address(label: &str) -> Address {
    let bytes = label.as_bytes();
    let mut out = [0u8; 32];
    let mut at = 0;
    while at < bytes.len() && at < 32 {
        out[at] = bytes[at];
        at += 1;
    }
    Address::new_from_array(out)
}

/// **A chain a test holds**: the accounts it was given, and those it was
/// told are not on chain. Every other address is not held.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chain {
    held: HashMap<Address, Account, Folding>,
    absent: HashSet<Address, Folding>,
}

/// **How a chain's maps hash an address**: its words folded in turn, then
/// mixed as splitmix64 finishes. The standard hasher keeps a map safe from
/// keys chosen against it, which a test's addresses are not, and costs a
/// made-up pool's quote more than its arithmetic does: a store finds an
/// account as cheaply as this, and a search measured on these pools is
/// to be the search's time, not the map's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Folding;

impl BuildHasher for Folding {
    type Hasher = Folded;

    fn build_hasher(&self) -> Folded {
        Folded(0)
    }
}

/// What [`Folding`] has folded so far.
#[derive(Debug, Clone, Copy)]
pub struct Folded(u64);

impl Hasher for Folded {
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.0 = (self.0.rotate_left(5) ^ u64::from_le_bytes(word))
                .wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
    }

    fn finish(&self) -> u64 {
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

impl Chain {
    pub fn new() -> Chain {
        Chain::default()
    }

    /// Holds `account` at `key`, in place of whatever was said of it.
    pub fn put(&mut self, key: Address, account: Account) -> &mut Chain {
        self.absent.remove(&key);
        self.held.insert(key, account);
        self
    }

    /// Holds that nothing is at `key` on chain.
    pub fn gone(&mut self, key: Address) -> &mut Chain {
        self.held.remove(&key);
        self.absent.insert(key);
        self
    }

    /// Holds nothing of `key` any more: neither an account nor its
    /// absence.
    pub fn forget(&mut self, key: &Address) -> &mut Chain {
        self.held.remove(key);
        self.absent.remove(key);
        self
    }

    /// Holds `account` at `key` unless something is said of `key` already.
    pub fn put_if_unknown(&mut self, key: Address, account: Account) -> &mut Chain {
        if !self.knows(&key) {
            self.put(key, account);
        }
        self
    }

    /// `true` where the chain holds an account at `key` or its absence.
    pub fn knows(&self, key: &Address) -> bool {
        self.held.contains_key(key) || self.absent.contains(key)
    }

    /// Every account held, in no order.
    pub fn iter(&self) -> impl Iterator<Item = (&Address, &Account)> {
        self.held.iter()
    }
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        if let Some(account) = self.held.get(key) {
            Held::Present(account.clone())
        } else if self.absent.contains(key) {
            Held::Absent
        } else {
            Held::NotHeld
        }
    }
}

/// An account of `owner` with `data`, holding `lamports`.
pub fn account(owner: Address, data: Vec<u8>, lamports: u64) -> Account {
    Account {
        data: Arc::from(data),
        owner,
        lamports,
    }
}

/// The lamports a made-up account holds: what keeps it, as far as a test
/// can tell.
pub const LAMPORTS: u64 = 2_039_280;

/// The length of a mint without extensions, and of a token account.
pub const MINT_LEN: usize = 82;
pub const TOKEN_ACCOUNT_LEN: usize = 165;

/// A Token-2022 extension's type: `TransferFeeConfig`.
const TRANSFER_FEE_CONFIG: u16 = 1;
/// A Token-2022 extension's type: `Pausable`.
const PAUSABLE: u16 = 26;

/// **A made-up mint**: what a test says of it. Its bytes are those the
/// token program writes ([`Mint::account`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mint {
    pub token_program: Address,
    pub decimals: u8,
    pub supply: u64,
    /// The transfer fee, under Token-2022 only.
    pub fee: Option<TransferFeeConfig>,
    /// Paused by its issuer, under Token-2022 only: the extension is
    /// written either way where it is `Some`.
    pub paused: Option<bool>,
}

impl Mint {
    /// A mint of the token program, of `decimals`.
    pub const fn spl(decimals: u8) -> Mint {
        Mint {
            token_program: TOKEN_PROGRAM,
            decimals,
            supply: 1_000_000_000_000_000,
            fee: None,
            paused: None,
        }
    }

    /// A mint of Token-2022 with no extension, of `decimals`.
    pub const fn token_2022(decimals: u8) -> Mint {
        Mint {
            token_program: TOKEN_2022_PROGRAM,
            ..Mint::spl(decimals)
        }
    }

    /// The same mint, under Token-2022, with a transfer fee of `bps` up
    /// to `maximum` in both schedules.
    pub const fn with_fee(self, bps: u16, maximum: u64) -> Mint {
        let schedule = dad_token::TransferFee {
            epoch: 0,
            maximum_fee: maximum,
            transfer_fee_basis_points: bps,
        };
        Mint {
            token_program: TOKEN_2022_PROGRAM,
            fee: Some(TransferFeeConfig {
                older: schedule,
                newer: schedule,
            }),
            ..self
        }
    }

    /// The same mint, under Token-2022, with the extension that lets its
    /// issuer pause it, paused or not.
    pub const fn pausable(self, paused: bool) -> Mint {
        Mint {
            token_program: TOKEN_2022_PROGRAM,
            paused: Some(paused),
            ..self
        }
    }

    /// The mint's bytes: the 82 of every mint; under Token-2022 with an
    /// extension, zeros to 165, the byte that says "mint", and each
    /// extension as its type, its length and its value.
    pub fn bytes(&self) -> Vec<u8> {
        let mut d = vec![0u8; MINT_LEN];
        // No mint authority (a `COption` of none), the supply, the
        // decimals, initialized, no freeze authority.
        d[36..44].copy_from_slice(&self.supply.to_le_bytes());
        d[44] = self.decimals;
        d[45] = 1;
        if self.fee.is_none() && self.paused.is_none() {
            return d;
        }
        d.resize(TOKEN_ACCOUNT_LEN, 0);
        d.push(1);
        if let Some(fee) = &self.fee {
            let mut value = vec![0u8; 72];
            for schedule in [fee.older, fee.newer] {
                value.extend_from_slice(&schedule.epoch.to_le_bytes());
                value.extend_from_slice(&schedule.maximum_fee.to_le_bytes());
                value.extend_from_slice(&schedule.transfer_fee_basis_points.to_le_bytes());
            }
            extension(&mut d, TRANSFER_FEE_CONFIG, &value);
        }
        if let Some(paused) = self.paused {
            let mut value = vec![0u8; 32];
            value.push(u8::from(paused));
            extension(&mut d, PAUSABLE, &value);
        }
        d
    }

    /// The mint's account, owned by its token program.
    pub fn account(&self) -> Account {
        account(self.token_program, self.bytes(), LAMPORTS)
    }

    /// What arrives of a transfer of `amount` at `epoch`: what its fee
    /// leaves. What `dad_venue::check::Kept` is given.
    pub fn kept(&self, amount: u64, epoch: u64) -> u64 {
        match &self.fee {
            Some(fee) => fee.amount_after_fee(amount, epoch).unwrap_or(0),
            None => amount,
        }
    }
}

fn extension(d: &mut Vec<u8>, kind: u16, value: &[u8]) {
    d.extend_from_slice(&kind.to_le_bytes());
    // An extension's value is far under 64 KiB.
    d.extend_from_slice(&(value.len() as u16).to_le_bytes());
    d.extend_from_slice(value);
}

/// **A token account** of `mint` under `token_program`, owned by `owner`,
/// holding `amount`: 165 bytes, initialized.
pub fn token_account(
    mint: &Address,
    owner: &Address,
    amount: u64,
    token_program: &Address,
) -> Account {
    let mut d = vec![0u8; TOKEN_ACCOUNT_LEN];
    d[..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(owner.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = 1;
    account(*token_program, d, LAMPORTS)
}

/// The same token account, frozen.
pub fn frozen(mut account: Account) -> Account {
    let mut d = account.data.to_vec();
    if let Some(state) = d.get_mut(108) {
        *state = 2;
    }
    account.data = Arc::from(d);
    account
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::{account as token, mint};

    /// **A chain's hash tells apart addresses one byte apart**, at every
    /// byte, labels that share their head among them, and a chain finds
    /// each of a thousand.
    #[test]
    fn a_chains_hash_tells_addresses_apart() {
        let hash = |key: &Address| Folding.hash_one(key);
        let mut seen = HashSet::new();
        for at in 0..32 {
            for value in [1u8, 2, 128, 255] {
                let mut bytes = *address("request perf pool").as_array();
                bytes[at] ^= value;
                assert!(seen.insert(hash(&Address::new_from_array(bytes))));
            }
        }
        let mut chain = Chain::new();
        let keys: Vec<Address> = (0..1_000).map(|n| address(&format!("pool {n}"))).collect();
        for (n, key) in keys.iter().enumerate() {
            chain.put(*key, account(TOKEN_PROGRAM, vec![1; n % 7], n as u64));
        }
        for (n, key) in keys.iter().enumerate() {
            assert!(matches!(chain.get(key), Held::Present(a) if a.lamports == n as u64));
        }
        assert_eq!(chain.get(&address("no pool")), Held::NotHeld);
    }

    /// The bytes are what the token crate reads them as.
    #[test]
    fn a_made_up_mint_and_account_read_as_the_token_programs_write_them() {
        let plain = Mint::spl(6).bytes();
        assert_eq!(plain.len(), MINT_LEN);
        assert_eq!(mint::decimals(&plain), Ok(6));
        assert_eq!(mint::transfer_fee_config(&plain), Ok(None));

        let taxed = Mint::spl(9).with_fee(250, 1_000_000).pausable(true);
        let bytes = taxed.bytes();
        assert_eq!(taxed.token_program, TOKEN_2022_PROGRAM);
        assert_eq!(mint::decimals(&bytes), Ok(9));
        assert_eq!(mint::transfer_fee_config(&bytes), Ok(taxed.fee));
        let guards = mint::transfer_guards(&bytes).unwrap();
        assert!(guards.paused && guards.guarded);
        assert_eq!(taxed.kept(10_000, 0), 9_750);
        assert_eq!(Mint::spl(6).kept(10_000, 0), 10_000);

        let key = address("a mint");
        let owner = address("a wallet");
        let held = token_account(&key, &owner, 42, &TOKEN_2022_PROGRAM);
        let read = token::decode(&held.data, &held.owner).unwrap();
        assert_eq!((read.mint, read.owner, read.amount), (key, owner, 42));
        assert!(!read.frozen);
        assert!(
            token::decode(&frozen(held).data, &TOKEN_2022_PROGRAM)
                .unwrap()
                .frozen
        );
    }

    #[test]
    fn a_chain_holds_what_it_was_told_and_nothing_else() {
        let (a, b, c) = (address("a"), address("b"), address("c"));
        let mut chain = Chain::new();
        chain.put(a, Mint::spl(6).account()).gone(b);
        assert!(matches!(chain.get(&a), Held::Present(_)));
        assert_eq!(chain.get(&b), Held::Absent);
        assert_eq!(chain.get(&c), Held::NotHeld);
        chain.put_if_unknown(b, Mint::spl(6).account());
        assert_eq!(chain.get(&b), Held::Absent, "what is said stays said");
        chain.forget(&b).forget(&a);
        assert_eq!(
            (chain.get(&a), chain.get(&b)),
            (Held::NotHeld, Held::NotHeld)
        );
        assert_ne!(address("x"), address("y"));
        assert_eq!(address(""), Address::default());
    }
}
