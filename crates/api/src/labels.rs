//! **The words of the wire**: a venue's label in a route's steps and its
//! spellings in a request, and the words declines are counted by.
//!
//! A route's step names its venue by the module's label
//! ([`Info::label`]) through the build's dialect
//! ([`Dialect::venue_label`]): a quote and a build write the same word, and
//! a quote sent back is read by it. A request names venues by any of
//! their spellings (an identifier, a label, an alias), compared without
//! case or punctuation ([`Info::answers_to`]), and by the label the
//! build's dialect writes, compared the same way: a name a module's
//! spelling answers to is that module's first, whatever a dialect writes.
//!
//! `includeDex` (`dexes`) keeps only the venues it names; a list that
//! names none this router serves would keep every venue, the opposite of
//! what was asked, and is refused (`includeDex names no venue this router
//! serves: <names>`), as the router has always refused it. A name it
//! does not know beside one it does is left out. `excludeDex`
//! (`excludeDexes`) removes the venues it names and ignores the others.
//! An empty list is no filter. The venues are the build's: a list that
//! names only a venue another build serves and this one does not (a
//! private module left out of it) is that 400 too, where a router that
//! served it took it.
//!
//! Each decline is counted under its code's word: [`declines`] is the
//! list of those words, made from [`Code::ALL`], so a decline added to
//! the enum has its series without anybody adding it to a list.

use dad_search::market::VenueIx;
use dad_search::route::VenueSet;
use dad_venue::{Info, VenueId};

use crate::codes::Code;
use crate::dialect::Dialect;
use crate::parse::{echoed, Refused};

/// **What the wire knows of a build's venues**: each module's descriptor
/// in the order the modules were given, its place there being the
/// venue's place in a search's set ([`VenueIx`]); the venues a bundle may
/// cross; and the dialect labels are written in.
#[derive(Clone, Copy)]
pub struct Venues<'a> {
    infos: &'a [&'static Info],
    bundle_safe: VenueSet,
    dialect: &'a dyn Dialect,
}

impl std::fmt::Debug for Venues<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.infos.iter().map(|info| info.name))
            .finish()
    }
}

impl<'a> Venues<'a> {
    /// The venues of `infos`, every one of them safe in a bundle.
    pub fn new(infos: &'a [&'static Info], dialect: &'a dyn Dialect) -> Venues<'a> {
        Venues {
            infos,
            bundle_safe: VenueSet::ALL,
            dialect,
        }
    }

    /// The same venues, of which only `safe` may be crossed by a route
    /// asked for a bundle (`forJitoBundle`).
    #[must_use]
    pub fn bundle_safe(mut self, safe: VenueSet) -> Venues<'a> {
        self.bundle_safe = safe;
        self
    }

    /// The venues a bundle may cross.
    pub fn bundle(&self) -> VenueSet {
        self.bundle_safe
    }

    pub fn dialect(&self) -> &'a dyn Dialect {
        self.dialect
    }

    /// The venue at a search's place.
    pub fn info(&self, venue: VenueIx) -> Option<&'static Info> {
        self.infos.get(usize::from(venue.0)).copied()
    }

    /// The place of the venue whose number is `id`, and its descriptor.
    pub fn by_id(&self, id: VenueId) -> Option<(VenueIx, &'static Info)> {
        self.places().find(|(_, info)| info.id == id)
    }

    /// **The place of the venue `name` names**: the venue that answers to
    /// it ([`Info::answers_to`]), else the one whose label the dialect
    /// writes as it, both compared without case or punctuation. A name
    /// with no ASCII letter or digit names none.
    pub fn named(&self, name: &str) -> Option<(VenueIx, &'static Info)> {
        let wanted = fold(name);
        if wanted.is_empty() {
            return None;
        }
        self.places()
            .find(|(_, info)| info.answers_to(name))
            .or_else(|| {
                self.places()
                    .find(|(_, info)| fold(self.label_of(info)) == wanted)
            })
    }

    /// **A venue whose label a request does not read as that venue.**
    /// The venue, the label, and the venue the request reads it as; the
    /// third is none where the label names no venue. The first such
    /// venue, in the order the modules were given.
    pub fn mislabelled(&self) -> Option<(&'static Info, &'static str, Option<&'static Info>)> {
        self.places().find_map(|(at, info)| {
            let label = self.label_of(info);
            match self.named(label) {
                Some((found, _)) if found == at => None,
                Some((_, other)) => Some((info, label, Some(other))),
                None => Some((info, label, None)),
            }
        })
    }

    /// The label a venue is written with: its module's, through the
    /// dialect.
    pub fn label_of(&self, info: &Info) -> &'static str {
        self.dialect.venue_label(info)
    }

    /// The label of the venue at a search's place; `None` for a place no
    /// venue has.
    pub fn label(&self, venue: VenueIx) -> Option<&'static str> {
        self.info(venue).map(|info| self.label_of(info))
    }

    /// The label of the venue whose number is `id`.
    pub fn label_by_id(&self, id: VenueId) -> Option<&'static str> {
        self.by_id(id).map(|(_, info)| self.label_of(info))
    }

    /// Every venue, with its place. A registry has at most as many as a
    /// set has places; a place past those is in no set.
    fn places(&self) -> impl Iterator<Item = (VenueIx, &'static Info)> + '_ {
        self.infos
            .iter()
            .take(usize::from(VenueSet::PLACES))
            .enumerate()
            .map(|(at, info)| (VenueIx(at as u16), *info))
    }

    /// **The venues `includeDex` keeps**: every venue where the list is
    /// empty; else those it names, and a 400 where it names none this
    /// router serves.
    pub fn include(&self, names: &[String]) -> Result<VenueSet, Refused> {
        if names.is_empty() {
            return Ok(VenueSet::ALL);
        }
        let mut set = VenueSet::NONE;
        let mut unknown = Vec::new();
        for name in names {
            match self.named(name) {
                Some((at, _)) => set = set.with(at),
                None => unknown.push(echoed(name)),
            }
        }
        if set.is_empty() {
            return Err(Refused::bad(format!(
                "includeDex names no venue this router serves: {}",
                unknown.join(", ")
            )));
        }
        Ok(set)
    }

    /// **`venues` without those `excludeDex` names**; a name it does not
    /// know removes nothing.
    pub fn exclude(&self, mut venues: VenueSet, names: &[String]) -> VenueSet {
        for name in names {
            if let Some((at, _)) = self.named(name) {
                venues = venues.without(at);
            }
        }
        venues
    }
}

/// A name as it is compared: its ASCII letters and digits, lower case.
fn fold(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// **The words declines are counted by**: the code's word of every code
/// whose answer is a decline, once each, in the order of [`Code::ALL`].
/// Made from the enum: a code added there is a series here.
pub fn declines() -> Vec<&'static str> {
    let mut words: Vec<&'static str> = Vec::new();
    for code in Code::ALL {
        if code.writes_code() && !words.contains(&code.code()) {
            words.push(code.code());
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::English;
    use dad_venue::Venue;

    fn infos() -> [&'static Info; 3] {
        [
            dad_testkit::KIT_VAULTS.info(),
            dad_testkit::KIT_WALK.info(),
            dad_testkit::KIT_CURVE.info(),
        ]
    }

    /// A venue answers to each of its spellings, without case or
    /// punctuation; a list of names only unknown is refused, a mixed one
    /// keeps what it knows, an empty one keeps all.
    #[test]
    fn a_venue_is_named_by_any_spelling() {
        let infos = infos();
        let venues = Venues::new(&infos, &English);
        for name in ["KitWalk", "Kit Walk", "kit-walk", "KIT_WALK", " kit walk "] {
            assert_eq!(
                venues.named(name).map(|(at, _)| at),
                Some(VenueIx(1)),
                "{name}"
            );
        }
        assert!(venues.named("--").is_none());
        let only_walk = venues.include(&["kit walk".into(), "Elsewhere".into()]);
        assert_eq!(only_walk.unwrap(), VenueSet::NONE.with(VenueIx(1)));
        assert_eq!(venues.include(&[]).unwrap(), VenueSet::ALL);
        let none = venues.include(&["Elsewhere".into(), "Nowhere".into()]);
        assert_eq!(
            none.unwrap_err().detail,
            "includeDex names no venue this router serves: Elsewhere, Nowhere"
        );
        let less = venues.exclude(VenueSet::ALL, &["kit-curve".into(), "Elsewhere".into()]);
        assert!(less.has(VenueIx(0)) && less.has(VenueIx(1)) && !less.has(VenueIx(2)));
        assert_eq!(venues.label(VenueIx(2)), Some("Kit Curve"));
        assert_eq!(venues.label(VenueIx(3)), None);
        assert_eq!(venues.label_by_id(dad_testkit::WALK_ID), Some("Kit Walk"));
    }
}
