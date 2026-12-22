//! **A venue reached through a wrapper**: the pools of [`KIT_VAULTS`], which
//! its program owns, and a swap that calls another program. What a build of
//! two programs is tested with: [`Info::program`] is the wrapper's, and the
//! accounts it watches are the vaults' program's.

use std::sync::{Arc, LazyLock};

use dad_venue::{Accounts, Address, Candidate, Info, Named, Pool, Refusal, Role, Row, Scan, Venue};

use crate::accounts::address;
use crate::KIT_VAULTS;

/// The program the swap calls.
pub const WRAPPER: Address = address("kit wrapper program");

static INFO: LazyLock<Info> = LazyLock::new(|| Info {
    id: crate::WRAPPED_ID,
    name: "KitWrapped",
    label: "Kit Wrapped",
    aliases: &["kit-wrapped"],
    program: WRAPPER,
    ..*KIT_VAULTS.info()
});

/// The module: the vaults', under another program.
#[derive(Debug, Clone, Copy)]
pub struct KitWrapped;

pub static KIT_WRAPPED: KitWrapped = KitWrapped;

impl Venue for KitWrapped {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        KIT_VAULTS.derive(mint)
    }

    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        KIT_VAULTS.pool_of(role, data)
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        KIT_VAULTS.names(role, data)
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, data)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        KIT_VAULTS.scan(mint)
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        KIT_VAULTS.open(at, accounts)
    }

    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}
