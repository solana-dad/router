//! **A venue: one protocol, as one module.**

use std::sync::Arc;

use solana_address::Address;

use crate::account::Accounts;
use crate::info::{Info, Role};
use crate::pool::Pool;
use crate::quote::Refusal;
use crate::row::Row;

/// A pool to open: its address, and the mint it was found from when it was
/// found that way.
///
/// Most pools name their two mints in their own account, and their address
/// is all there is to say. Some do not: a bonding curve can be a PDA of its
/// mint whose account does not repeat it. Such a pool is found from the
/// mint ([`Venue::derive`]) or from a trade on it, and `mint` carries what
/// the account leaves out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Candidate {
    pub pool: Address,
    pub mint: Option<Address>,
    /// Which of the account's pairs to open, where it trades more than one
    /// ([`Venue::pairs`]): its place, from 0.
    pub pair: u16,
}

impl Candidate {
    /// A pool known by its address alone.
    pub const fn account(pool: Address) -> Candidate {
        Candidate {
            pool,
            mint: None,
            pair: 0,
        }
    }

    /// A pool found from one of its mints.
    pub const fn of_mint(pool: Address, mint: Address) -> Candidate {
        Candidate {
            pool,
            mint: Some(mint),
            pair: 0,
        }
    }
}

/// **What a pool's account says of its pair, in its own bytes**
/// ([`Venue::names`]): what a caller needs to put the pool between its two
/// mints before it opens it, and where the pool holds each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Named {
    /// The pool's two mints in the order of its pair
    /// ([`Pool::pair`]): the base, then the quote.
    pub mints: [Address; 2],
    /// The token account the pool holds each mint in, in the same order:
    /// the account whose balance is what the pool has of that side.
    /// `None` where the account does not name one.
    pub vaults: [Option<Address>; 2],
}

/// **One way to find the pools of a mint by reading a program's accounts**
/// ([`Venue::scan`]): the accounts `program` owns, of `len` bytes where it
/// says one, that carry the 32 bytes of `at.1` at offset `at.0`. What a
/// `getProgramAccounts` filter or a provider's index of accounts asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Scan {
    pub program: Address,
    /// The account's length, where the venue's pools have one: the length
    /// its [`Watch`](crate::Watch) of pools says.
    pub len: Option<u32>,
    pub at: (u16, [u8; 32]),
}

impl Scan {
    /// `true` if an account with this owner and these bytes is one this
    /// scan finds.
    pub fn matches(&self, owner: &Address, data: &[u8]) -> bool {
        let at = usize::from(self.at.0);
        *owner == self.program
            && self.len.is_none_or(|len| data.len() == len as usize)
            && data.get(at..at + 32) == Some(&self.at.1[..])
    }
}

/// One protocol.
///
/// A module is a value of this trait, registered in a
/// [`Registry`](crate::Registry) by the binary that uses it. It is the only
/// place its venue is named: nothing outside a module matches on a venue.
///
/// Three methods read an account's bytes alone, before anything is opened,
/// and each is defaulted so that a module written before them still
/// builds: [`Venue::names`], [`Venue::trading`] and [`Venue::scan`]. The
/// defaults say nothing, and [`check::bytes`](crate::check::bytes) is red
/// on a pool whose module could say something and does not: a module meets
/// the contract once it answers them.
pub trait Venue: Send + Sync + 'static {
    /// Who the venue is. Constant for the life of the process.
    fn info(&self) -> &'static Info;

    /// **The pools of `mint` whose address is derived, not read**: the PDAs
    /// a venue keeps one market per mint at. Pure: no account is read, and a
    /// candidate may not exist on chain. Empty for a venue whose pools are
    /// found only by their accounts.
    fn derive(&self, _mint: &Address) -> Vec<Candidate> {
        Vec::new()
    }

    /// **The pools a launch curve of `coin` migrates into, where they are
    /// derived and not the venue's own market of the coin**: the pools
    /// another venue's curve makes under configs of this venue's program,
    /// at addresses of the coin, its quote and a config. Pure, as
    /// [`Venue::derive`]; a candidate may not exist on chain, and most
    /// coins have none.
    ///
    /// A second tier: a caller reads them only where a coin has no pool
    /// that trades (none, or only curves that stopped) and when a curve
    /// of the coin stops, not for every coin it is asked for. A pool
    /// found this way is not one its coin derives: it names its mints in
    /// its own account, and a scan finds it ([`Venue::scan`]). Empty, the
    /// default.
    fn successors(&self, _coin: &Address) -> Vec<Candidate> {
        Vec::new()
    }

    /// **The pools a launch curve of `coin` quoted in `quote` migrates
    /// into**, where the venue derives them of the coin and that quote and
    /// [`Venue::derive`] does not name them: a curve quoted in a mint
    /// beside the few the coin's own derivation tries. Asked when a curve
    /// of the coin stops, with the curve's other mint: what the stop's
    /// pair is measured against once one of them prices. Pure, as
    /// [`Venue::derive`]. Empty, the default.
    fn successors_in(&self, _coin: &Address, _quote: &Address) -> Vec<Candidate> {
        Vec::new()
    }

    /// **The pools of `a` and `b` at the venue's fee tiers**, where an
    /// address is derived of the two mints and a tier, not of a mint alone:
    /// one for each tier the program has, at its address under the config
    /// its pools are made under. Pure, as [`Venue::derive`]; most do not
    /// exist on chain, and [`Venue::scan`] finds those that do. A caller
    /// reads them for the few coins it is started for, where no scan is to
    /// be had: a pair has dozens. Empty, the default.
    fn tiers(&self, _a: &Address, _b: &Address) -> Vec<Candidate> {
        Vec::new()
    }

    /// **The pool an account of the venue belongs to**, for an account that
    /// is not a pool (a tick array names its pool): the caller re-reads
    /// that pool's [`Pool::reads`] when the account appears. `None` where
    /// the account does not say, or is shared by many pools.
    fn pool_of(&self, _role: Role, _data: &[u8]) -> Option<Address> {
        None
    }

    /// **The pair of a pool, from its account's bytes alone**: its two
    /// mints as [`Pool::pair`] orders them, and the vault of each where the
    /// account names it. No account is read and no address derived: a
    /// caller puts a pool between its mints when its account is written,
    /// before it opens it.
    ///
    /// `None` for an account that is not a pool's (`role` is not
    /// [`Role::Pool`], or the bytes do not read as one), and for a pool
    /// whose account does not carry both of its mints: a bonding curve that
    /// is a PDA of its mint, a pool that keeps its quote mint in a config.
    /// Such a pool is put between its mints once it is opened. Where the
    /// account carries both, the answer is the pair the pool opens with
    /// ([`check::bytes`](crate::check::bytes)); an account `open` refuses
    /// for what other accounts say can still be named.
    fn names(&self, _role: Role, _data: &[u8]) -> Option<Named> {
        None
    }

    /// **The one address that owns every vault of the venue's pools**,
    /// where they are priced on their vaults' balances and share it: tokens
    /// sent straight to a vault move the price in a transaction that names
    /// no program of the venue, and a caller that follows token accounts by
    /// their owner sees them come. `None`, the default: each pool owns its
    /// own, or no vault is read for the price.
    fn vaults_owner(&self) -> Option<Address> {
        None
    }

    /// **How many pairs the pool of an account trades**, from its bytes
    /// alone: one, the default, but for a pool of more than two mints,
    /// which trades each two of them. Every pair is a pool of its own to a
    /// caller ([`Candidate::pair`]), its [`Pool::key`] the one account: a
    /// swap on one moves the others, so no route crosses two of them.
    /// Asked of an account whose role is [`Role::Pool`].
    fn pairs(&self, _data: &[u8]) -> u16 {
        1
    }

    /// **What the account says of the pair at the place `pair`**
    /// ([`Venue::pairs`]), as [`Venue::names`] says it of a pool of one:
    /// that answer for the first, the default, and nothing of the others.
    fn names_pair(&self, role: Role, data: &[u8], pair: u16) -> Option<Named> {
        match pair {
            0 => self.names(role, data),
            _ => None,
        }
    }

    /// **The pools of `mint` the module knows by their addresses**: those
    /// of a program that makes no more, whose accounts do not carry their
    /// mints, so that neither a derivation nor a scan finds them. Pure.
    /// Each names its pool alone: all its pairs are opened once its
    /// account is held. Empty, the default.
    fn known(&self, _mint: &Address) -> Vec<Address> {
        Vec::new()
    }

    /// **Whether a pool trades, as its account's bytes say**: `Some(false)`
    /// where they stop it (a curve complete, a status that does not swap, a
    /// pool disabled), so that every quote of it is
    /// [`Refusal::Inactive`] whatever else is held and at any time, until
    /// the account is written again; `Some(true)` where they do not. A pool
    /// that trades by its bytes can still be `inactive` for what another
    /// account or the clock says: a time it opens at, a vault frozen, a
    /// mint paused, a switch in a config. `None` for an account that is not
    /// a pool's.
    ///
    /// A caller learns from it that a pool stopped when its account is
    /// written, whether or not anyone quoted it.
    fn trading(&self, _role: Role, _data: &[u8]) -> Option<bool> {
        None
    }

    /// **How to find the pools of `mint` that [`Venue::derive`] does not
    /// give**: the scans of the venue's program that find every pool whose
    /// account carries `mint` where the venue keeps a mint of its pair.
    /// Pure. Empty for a venue whose pools are all derived.
    fn scan(&self, _mint: &Address) -> Vec<Scan> {
        Vec::new()
    }

    /// **Whether a router lists every pool of the venue once, at its
    /// start**: `true` for a venue of thousands of pools at most, many of
    /// which trade seldom, so that a pool is quoted before its next trade
    /// writes it. The router scans the venue's program by each
    /// [`Watch`](crate::Watch) of [`Role::Pool`] in its
    /// [`Info`] (owner, first bytes, length), reads what the
    /// scan names, and keeps each account [`Venue::names`] reads as a pool.
    /// `false`, the default: a venue of many pools (a launchpad's curves),
    /// whose pools are found by [`Venue::derive`], [`Venue::scan`] and
    /// the feed's writes.
    fn census(&self) -> bool {
        false
    }

    /// **The instructions of the venue's program that are swaps**, each
    /// by the first bytes of its data (an Anchor discriminator, a tag): what
    /// a caller that reads the chain's transactions counts as a trade of
    /// the venue, with no decoder. An instruction that claims a fee, adds
    /// liquidity, creates a pool or only logs is none of them. Empty, the
    /// default: no instruction of the venue is read as a trade. Where the
    /// first bytes do not tell a swap, [`Venue::is_swap`] does.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[]
    }

    /// **Whether an instruction of the venue's program with this `data` is
    /// a swap**: what a caller that reads the chain's transactions asks, on
    /// bytes anyone wrote. The default: it starts as one of
    /// [`Venue::swaps`]. A module says it itself where its program tells a
    /// swap by something else (a tag that is not at the start, the length of
    /// the data).
    fn is_swap(&self, data: &[u8]) -> bool {
        self.swaps().iter().any(|swap| data.starts_with(swap))
    }

    /// **Where a swap that does not write its pool names it**: the places,
    /// among the accounts of each swap ([`Venue::is_swap`]), of the
    /// pool and of the two mints of its pair. A feed brings the accounts a
    /// transaction writes, so it never brings such a pool: a caller that
    /// reads the chain's transactions learns of the pool from here, with
    /// no read. `None`, the default: a swap writes its pool.
    fn unwritten(&self) -> Option<[usize; 3]> {
        None
    }

    /// **Which of the module's prices these are**: raised by one each time
    /// the module is corrected to price otherwise on builds it named
    /// already. What a router keeps of how the venue's quotes stood to its
    /// fills is of one revision: it learns it afresh on the next, where a
    /// gap of the module before would let a new build in with it. `0`, the
    /// default: never corrected so.
    fn revision(&self) -> u32 {
        0
    }

    /// **Open a pool from its account.** The account must be owned by the
    /// venue's program: bytes that read as a pool under another owner are
    /// [`Refusal::Degenerate`]. An account the opening reads and the caller
    /// does not hold is [`Refusal::NotHeld`] with its address.
    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal>;

    /// The row the venue needs in the `swap` program's config.
    fn row(&self) -> Row;
}
