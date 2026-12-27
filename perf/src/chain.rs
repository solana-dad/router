//! **The chain a measurement runs on**: the accounts of a recorded case,
//! held in memory as a router's store would hand them to a module.
//!
//! The cases are the ones the proofs run on (`conformance/cases`): a
//! folder with `case.txt`, which names every account, and
//! `accounts/<address>.bin` with each account's data. Only the lines a
//! module reads through [`Accounts`] are taken here: the accounts, the
//! clock and the rent. The programs are not loaded: nothing is executed.
//!
//! An address a case does not name is answered as not on chain, as the
//! proofs' own bench answers it.
//!
//! A [`Chain`] counts nothing: a call is timed on it as it is. What a
//! call reads is counted on a [`Traced`] view of it, apart from the
//! timing.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dad_token::address::RENT_SYSVAR;
use dad_venue::{Account, Accounts, Address, Clock, Held};

/// The owner of the chain's sysvar accounts.
const SYSVAR_OWNER: Address =
    Address::from_str_const("Sysvar1111111111111111111111111111111111111");

/// The wallet that trades and pays in every measurement: the first wallet
/// of the proofs' bench. It holds no token account on any case.
pub const TRADER: Address = Address::new_from_array([0xD0; 32]);

/// The reads a trace has room for before it has to grow.
pub const TRACE_ROOM: usize = 4_096;

/// The folder of the recorded cases: `conformance/cases`, next to this
/// workspace.
pub fn cases_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance/cases")
}

/// A recorded case, in memory.
pub struct Chain {
    held: HashMap<Address, Account>,
    clock: Clock,
}

impl Chain {
    /// The case in the folder `dir`.
    pub fn load(dir: &Path) -> Result<Chain, String> {
        let manifest = dir.join("case.txt");
        let text = std::fs::read_to_string(&manifest)
            .map_err(|e| format!("{}: {e}", manifest.display()))?;
        let mut held = HashMap::new();
        let mut clock = None;
        for (n, line) in text.lines().enumerate() {
            let at = || format!("{}:{}", manifest.display(), n + 1);
            let words: Vec<&str> = line
                .split('#')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .collect();
            let key = |word: &str| {
                word.parse::<Address>()
                    .map_err(|_| format!("{}: `{word}` is not an address", at()))
            };
            let number = |word: &str| {
                word.parse::<u64>()
                    .map_err(|_| format!("{}: `{word}` is not a number", at()))
            };
            match words.as_slice() {
                ["clock", slot, _, epoch, _, unix] => {
                    clock = Some(Clock {
                        slot: number(slot)?,
                        unix_timestamp: unix
                            .parse::<i64>()
                            .map_err(|_| format!("{}: `{unix}` is not a number", at()))?,
                        epoch: number(epoch)?,
                    });
                }
                ["rent", per_byte] => {
                    // The `Rent` sysvar as the chain holds it today: the
                    // rate, a threshold of one, the burn.
                    let mut data = number(per_byte)?.to_le_bytes().to_vec();
                    data.extend_from_slice(&1.0f64.to_le_bytes());
                    data.push(50);
                    held.insert(
                        RENT_SYSVAR,
                        Account {
                            data: Arc::from(data),
                            owner: SYSVAR_OWNER,
                            lamports: 1,
                        },
                    );
                }
                ["account", address, owner, lamports] => {
                    let address = key(address)?;
                    let path = dir.join("accounts").join(format!("{address}.bin"));
                    let data =
                        std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                    held.insert(
                        address,
                        Account {
                            data: Arc::from(data),
                            owner: key(owner)?,
                            lamports: number(lamports)?,
                        },
                    );
                }
                // A byte the proofs read other than the chain had it
                // (`conformance/src/case.rs`), which the bench holds.
                ["read-as", address, offset, _, reads] => {
                    let address = key(address)?;
                    let offset = number(offset)? as usize;
                    let reads = reads
                        .parse::<u8>()
                        .map_err(|_| format!("{}: `{reads}` is not a byte", at()))?;
                    let account = held
                        .get_mut(&address)
                        .ok_or_else(|| format!("{}: {address} is not held", at()))?;
                    let mut data = account.data.to_vec();
                    *data
                        .get_mut(offset)
                        .ok_or_else(|| format!("{}: no byte {offset}", at()))? = reads;
                    account.data = Arc::from(data);
                }
                // Not on chain: what every address the case does not hold
                // is answered as. The slot is the clock's; the programs
                // are not run.
                [] | ["absent", _] | ["slot", _] | ["program", ..] => {}
                _ => return Err(format!("{}: `{line}` is not a line of a case", at())),
            }
        }
        Ok(Chain {
            held,
            clock: clock.ok_or_else(|| format!("{}: no `clock` line", manifest.display()))?,
        })
    }

    /// The case `name` of [`cases_dir`].
    pub fn recorded(name: &str) -> Result<Chain, String> {
        Chain::load(&cases_dir().join(name))
    }

    /// The chain's clock at the case's slot.
    pub fn clock(&self) -> Clock {
        self.clock
    }

    /// The addresses of the accounts the case holds, in their order.
    pub fn keys(&self) -> Vec<Address> {
        let mut keys: Vec<Address> = self.held.keys().copied().collect();
        keys.sort();
        keys
    }

    /// The length of the account at `key`, if the case holds it: what a
    /// store answers without handing the account out.
    pub fn len_of(&self, key: &Address) -> Option<usize> {
        self.held.get(key).map(|account| account.data.len())
    }

    /// The account at `key`, if the case holds it, without a module
    /// asking: what a measurement looks at for itself.
    pub fn held(&self, key: &Address) -> Option<&Account> {
        self.held.get(key)
    }
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.held
            .get(key)
            .map_or(Held::Absent, |account| Held::Present(account.clone()))
    }
}

/// **Accounts, with every read of them written down**: the same answers
/// as the accounts it stands in front of, and the address of each read
/// kept in order, an address once for every read of it.
///
/// The list has room for [`TRACE_ROOM`] reads from the start, so that
/// keeping it asks nothing of the allocator while a call is counted.
pub struct Traced<'a> {
    accounts: &'a dyn Accounts,
    read: RefCell<Vec<Address>>,
}

impl<'a> Traced<'a> {
    pub fn new(accounts: &'a dyn Accounts) -> Traced<'a> {
        Traced {
            accounts,
            read: RefCell::new(Vec::with_capacity(TRACE_ROOM)),
        }
    }

    /// The addresses read, in order.
    pub fn into_read(self) -> Vec<Address> {
        self.read.into_inner()
    }
}

impl Accounts for Traced<'_> {
    fn get(&self, key: &Address) -> Held {
        self.read.borrow_mut().push(*key);
        self.accounts.get(key)
    }
}

/// **Accounts that stand**: the same answers as the accounts it stands in
/// front of, at a moment of their own, as a state of the index answers
/// ([`Accounts::moment`]).
pub struct Standing<'a>(pub &'a dyn Accounts);

impl Accounts for Standing<'_> {
    fn get(&self, key: &Address) -> Held {
        self.0.get(key)
    }

    fn moment(&self) -> u64 {
        1
    }

    fn supply_moment(&self) -> u64 {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_case_is_held_with_its_clock_and_its_rent() {
        let chain = Chain::recorded("pumpfun-sol").unwrap();
        assert_eq!(chain.clock().slot, 477_781_575);
        assert_eq!(chain.clock().epoch, 1_105);
        assert_eq!(
            dad_token::rent::lamports_per_byte_or_ceiling(&chain),
            Some(5_080)
        );
        // The fifteen accounts of the case and the sysvar.
        assert_eq!(chain.keys().len(), 16);
        assert!(chain.keys().is_sorted());
        assert_eq!(chain.len_of(&RENT_SYSVAR), Some(17));
        assert_eq!(chain.held(&RENT_SYSVAR).map(|rent| rent.lamports), Some(1));
    }

    #[test]
    fn what_a_case_does_not_hold_is_not_on_chain() {
        let chain = Chain::recorded("pumpfun-sol").unwrap();
        assert_eq!(chain.get(&TRADER), Held::Absent);
        assert_eq!(chain.len_of(&TRADER), None);
        assert!(chain.held(&TRADER).is_none());
    }

    #[test]
    fn a_trace_lists_every_read_and_answers_as_the_accounts_do() {
        let chain = Chain::recorded("pumpfun-sol").unwrap();
        let traced = Traced::new(&chain);
        assert_eq!(traced.get(&TRADER), Held::Absent);
        assert_eq!(traced.get(&RENT_SYSVAR), chain.get(&RENT_SYSVAR));
        assert_eq!(traced.get(&TRADER), Held::Absent);
        assert_eq!(traced.into_read(), [TRADER, RENT_SYSVAR, TRADER]);
        assert_eq!(Traced::new(&()).into_read(), []);
    }

    /// Keeping the trace asks nothing of the allocator while there is
    /// room: a count taken through it is the call's own.
    #[test]
    fn a_trace_allocates_nothing_while_it_has_room() {
        let traced = Traced::new(&());
        let ((), made) = crate::count::counted(|| {
            for _ in 0..TRACE_ROOM {
                traced.get(&TRADER);
            }
        });
        assert_eq!(made.allocations, 0);
        assert_eq!(traced.into_read().len(), TRACE_ROOM);
    }

    #[test]
    fn a_folder_that_is_not_a_case_is_refused() {
        assert!(Chain::recorded("no-such-case").is_err());
    }
}
