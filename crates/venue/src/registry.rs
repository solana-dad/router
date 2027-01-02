//! **The venues of a build.**
//!
//! A registry is an explicit value: the binary lists the modules it is
//! built with and hands the list over. Nothing registers itself, nothing is
//! loaded at run time, and a build that adds modules of its own (private
//! ones included) does it the same way, with the same list.
//!
//! ```
//! use dad_venue::{Registry, RegistryError, Venue};
//!
//! /// The modules of a build: the public ones, then the build's own.
//! fn registry(
//!     public: Vec<&'static dyn Venue>,
//!     mine: Vec<&'static dyn Venue>,
//! ) -> Result<Registry, RegistryError> {
//!     Registry::new(public.into_iter().chain(mine))
//! }
//!
//! assert!(registry(Vec::new(), Vec::new())?.is_empty());
//! # Ok::<(), RegistryError>(())
//! ```

use std::collections::{BTreeSet, HashMap};

use solana_address::Address;

use crate::info::{fold, Image, Info, Role, VenueId, Watch};
use crate::row::RowError;
use crate::venue::Venue;

/// Two modules that cannot be in one build, or one that cannot be in any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    /// Two modules with one number.
    Id(VenueId, &'static str, &'static str),
    /// Two modules for one program: a deploy's config has one row a program.
    Program(Address, &'static str, &'static str),
    /// A name or an alias two modules answer to.
    Name(String, &'static str, &'static str),
    /// A module's identifier that is not one word of ASCII letters and
    /// digits, or a spelling of it with no letter or digit at all: every
    /// query would answer to it, or none.
    Spelling(&'static str, &'static str),
    /// A program two declarations load at two sizes, or one module loads
    /// twice: the bytes a transaction declares would be wrong for one of
    /// them.
    Image(Address, &'static str, &'static str),
    /// A row the `swap` program would refuse.
    Row(&'static str, RowError),
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RegistryError::Id(id, a, b) => write!(f, "{a} and {b} both have the number {id}"),
            RegistryError::Program(p, a, b) => write!(f, "{a} and {b} both name the program {p}"),
            RegistryError::Name(n, a, b) => write!(f, "{a} and {b} both answer to \"{n}\""),
            RegistryError::Spelling(name, s) => {
                write!(f, "{name}: \"{s}\" cannot be a venue's spelling")
            }
            RegistryError::Image(p, a, b) => {
                write!(f, "{a} and {b} do not load the program {p} as one image")
            }
            RegistryError::Row(name, e) => write!(f, "{name}: its row cannot be written: {e}"),
        }
    }
}

impl std::error::Error for RegistryError {}

/// The venues of a build, checked once.
pub struct Registry {
    venues: Vec<&'static dyn Venue>,
    /// The venues that watch accounts of each owner, in the order they were
    /// registered: an account is asked of those alone, not of every venue.
    owners: HashMap<Address, Vec<&'static dyn Venue>>,
}

/// The venues by name, in the order they were registered.
impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.venues.iter().map(|v| v.info().name))
            .finish()
    }
}

/// Every program a venue's instruction loads, with its image: its own, then
/// the others it names.
fn images(info: &'static Info) -> impl Iterator<Item = (Address, Image)> {
    std::iter::once((info.program, info.image)).chain(info.also_loads.iter().copied())
}

/// What one module says of itself that no build can hold.
fn check_alone(info: &'static Info) -> Result<(), RegistryError> {
    if !info.name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(RegistryError::Spelling(info.name, info.name));
    }
    // An empty identifier is caught here too: it folds to nothing.
    if let Some(blank) = info.spellings().find(|s| fold(s).is_empty()) {
        return Err(RegistryError::Spelling(info.name, blank));
    }
    for (i, (program, _)) in images(info).enumerate() {
        if images(info).take(i).any(|(earlier, _)| earlier == program) {
            return Err(RegistryError::Image(program, info.name, info.name));
        }
    }
    Ok(())
}

impl Registry {
    /// The registry of `venues`, or the first thing that keeps them out of
    /// one build:
    ///
    /// - a number, a program or a spelling that two of them claim;
    /// - an identifier or a spelling that cannot be compared;
    /// - a program loaded at two sizes;
    /// - a row that cannot be written.
    ///
    /// Two modules may watch the same accounts (a config both read): see
    /// [`Registry::roles`].
    pub fn new<I>(venues: I) -> Result<Registry, RegistryError>
    where
        I: IntoIterator<Item = &'static dyn Venue>,
    {
        let venues: Vec<&'static dyn Venue> = venues.into_iter().collect();
        for (i, v) in venues.iter().enumerate() {
            let a = v.info();
            check_alone(a)?;
            v.row().of(a).map_err(|e| RegistryError::Row(a.name, e))?;
            for w in venues.iter().take(i) {
                let b = w.info();
                if a.id == b.id {
                    return Err(RegistryError::Id(a.id, b.name, a.name));
                }
                if a.program == b.program {
                    return Err(RegistryError::Program(a.program, b.name, a.name));
                }
                for n in a.spellings() {
                    if b.answers_to(n) {
                        return Err(RegistryError::Name(fold(n), b.name, a.name));
                    }
                }
                for (program, image) in images(a) {
                    if images(b).any(|(p, other)| p == program && other != image) {
                        return Err(RegistryError::Image(program, b.name, a.name));
                    }
                }
            }
        }
        let mut owners: HashMap<Address, Vec<&'static dyn Venue>> = HashMap::new();
        for v in &venues {
            let watched: BTreeSet<Address> = v.info().watch.iter().map(|w| w.owner).collect();
            for owner in watched {
                owners.entry(owner).or_default().push(*v);
            }
        }
        Ok(Registry { venues, owners })
    }

    pub fn venues(&self) -> &[&'static dyn Venue] {
        &self.venues
    }

    pub fn len(&self) -> usize {
        self.venues.len()
    }

    pub fn is_empty(&self) -> bool {
        self.venues.is_empty()
    }

    pub fn by_id(&self, id: VenueId) -> Option<&'static dyn Venue> {
        self.venues.iter().copied().find(|v| v.info().id == id)
    }

    /// The venue whose swap instruction calls `program`.
    pub fn by_program(&self, program: &Address) -> Option<&'static dyn Venue> {
        self.venues
            .iter()
            .copied()
            .find(|v| v.info().program == *program)
    }

    /// **The image of a program a venue's instruction loads**: a venue's
    /// own program, or another one its instruction names. What a
    /// transaction's loaded-bytes budget counts for it. `None` for a
    /// program no venue of this registry declares.
    pub fn image(&self, program: &Address) -> Option<Image> {
        self.venues
            .iter()
            .flat_map(|v| images(v.info()))
            .find(|(loaded, _)| loaded == program)
            .map(|(_, image)| image)
    }

    /// The venue that answers to `name`: its name, its label or an alias,
    /// compared without case or punctuation. A name with no ASCII letter or
    /// digit is nobody's.
    pub fn by_name(&self, name: &str) -> Option<&'static dyn Venue> {
        self.venues
            .iter()
            .copied()
            .find(|v| v.info().answers_to(name))
    }

    /// **The venues an account matters to, and what it is to each**, from
    /// its owner and its bytes, in the order they were registered. More
    /// than one where modules read the same account (a fee config two
    /// venues of one protocol share): each of them is told.
    pub fn roles<'a>(
        &'a self,
        owner: &'a Address,
        data: &'a [u8],
    ) -> impl Iterator<Item = (&'static dyn Venue, Role)> + 'a {
        self.owners
            .get(owner)
            .into_iter()
            .flatten()
            .copied()
            .filter_map(move |v| v.info().role(owner, data).map(|r| (v, r)))
    }

    /// Every account filter of the build: what a feed subscribes to.
    pub fn watches(&self) -> impl Iterator<Item = (&'static dyn Venue, &'static Watch)> + '_ {
        self.venues
            .iter()
            .copied()
            .flat_map(|v| v.info().watch.iter().map(move |w| (v, w)))
    }
}
