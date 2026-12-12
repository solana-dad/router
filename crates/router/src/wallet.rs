//! **What is known of a wallet** for a build, from this request alone:
//! what the request says of its accounts (`userAccounts`), else
//! what one read in it found, else nothing. Nothing is remembered from
//! one request to the next: a fact kept across requests would make a
//! close revert, or a creation go missing, for a wallet that trades again
//! within seconds.
//!
//! - **Said** ([`Said`]): each account the request names is as it says;
//!   one it does not name is not known: created idempotently, never
//!   closed, its creation declared at the most it costs, the rent not
//!   exact. No read.
//! - **Read** ([`Read`]): the accounts a first build of the route asked
//!   about ([`Asked`]), read in one call: one not on chain is absent, one
//!   of lamports and no data a wallet of those lamports, any other there.
//!   One the read did not answer is not known.
//! - **Nothing** ([`dad_assembler::NoFacts`]): no `userAccounts`, and no
//!   read (`build.read_wallet = false`, or a node that did not answer in
//!   time): every account not known.

use std::cell::RefCell;
use std::collections::BTreeMap;

use dad_api::shapes::UserAccount;
use dad_assembler::{Fact, WalletFacts};
use dad_source::Read as NodeRead;
use dad_token::address::SYSTEM_PROGRAM;
use dad_venue::{Account, Accounts, Address, Held};

/// **What the request says of its accounts.**
pub(crate) struct Said<'a>(pub &'a [(Address, UserAccount)]);

impl WalletFacts for Said<'_> {
    fn fact(&self, account: &Address) -> Fact {
        match self.0.iter().find(|(key, _)| key == account) {
            Some((_, UserAccount::Exists)) => Fact::Exists,
            Some((_, UserAccount::Absent)) => Fact::Absent,
            // A wallet with lamports and no data: what it holds is not
            // said, and nothing reads the number.
            Some((_, UserAccount::SystemFunded)) => Fact::Lamports(0),
            None => Fact::NotKnown,
        }
    }
}

/// **A first build's questions**: every account it asked about, in the
/// order asked, each once; each answered not known.
#[derive(Default)]
pub(crate) struct Asked(RefCell<Vec<Address>>);

impl Asked {
    pub fn keys(self) -> Vec<Address> {
        self.0.into_inner()
    }
}

impl WalletFacts for Asked {
    fn fact(&self, account: &Address) -> Fact {
        let mut asked = self.0.borrow_mut();
        if !asked.contains(account) {
            asked.push(*account);
        }
        Fact::NotKnown
    }
}

/// **What one read in this request found**, by address: `None` not on
/// chain.
#[derive(Default)]
pub(crate) struct Read(pub BTreeMap<Address, Option<Account>>);

impl Read {
    pub fn of(reads: &[NodeRead]) -> Read {
        Read(
            reads
                .iter()
                .map(|read| (read.key, read.account.clone()))
                .collect(),
        )
    }
}

impl WalletFacts for Read {
    fn fact(&self, account: &Address) -> Fact {
        match self.0.get(account) {
            None => Fact::NotKnown,
            Some(None) => Fact::Absent,
            Some(Some(held)) if held.data.is_empty() && held.owner == SYSTEM_PROGRAM => {
                Fact::Lamports(held.lamports)
            }
            Some(Some(_)) => Fact::Exists,
        }
    }
}

/// **A pool's accounts with what this request read over them**: an
/// account a leg asked for that the router did not hold is answered from
/// the read, the rest from the pool's own state.
pub(crate) struct Over<'a> {
    pub read: &'a Read,
    pub held: &'a dyn Accounts,
}

impl Accounts for Over<'_> {
    fn get(&self, key: &Address) -> Held {
        match self.read.0.get(key) {
            Some(Some(account)) => Held::Present(account.clone()),
            Some(None) => Held::Absent,
            None => self.held.get(key),
        }
    }
}
