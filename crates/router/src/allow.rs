//! **What an instance follows of its build**: the venues it starts with,
//! and, under the full profile, the mints and pools it lets in.
//!
//! - **Venues** (`profile.venues`, `profile.exclude_venues`,
//!   `profile.experimental`, either profile): the modules a router starts
//!   with are the stable ones and the experimental ones the third names
//!   ([`Module::experimental`]), of those the ones the first names (all
//!   where it is `all`) less those the second names, each by any of its
//!   spellings ([`chosen`]). A venue left out is not in the build: its
//!   program is not asked of the feed, by owner or in transactions, and
//!   none of its pools is held. A name no module answers to, an
//!   experimental venue `profile.venues` names that is not turned on, or a
//!   choice that leaves no venue, stops the start, named.
//! - **Mints and pools** (`profile.mints`, `profile.pools`, the full
//!   profile): allowlists ([`Allow`]). A pool is followed where both its
//!   mints are listed (where `profile.mints` names any) and it is listed
//!   itself (where `profile.pools` names any). Each venue is held through
//!   [`Allowed`], which derives, scans and names nothing else and refuses
//!   to open a pool the lists leave out, so that no such pool is held,
//!   quoted or built through, whoever reads it. The feed is asked for the
//!   pools by what narrows them most ([`Allow::watch`]): with
//!   `profile.pools`, those pools by address in place of every venue's
//!   pools by owner; with `profile.mints`, each venue's pools by owner
//!   and, where the venue scans for a mint, by that mint's bytes too, and
//!   the pools a mint derives by address. Accounts a venue claims that are
//!   no pool (configs, arrays) are asked as before.

use std::sync::Arc;

use dad_source::{OwnerFilter, Want};
use dad_venue::{
    Accounts, Address, Candidate, Info, Named, Pool, Refusal, Registry, Role, Row, Scan, Venue,
    Watch,
};

use crate::module::Module;
use crate::settings::{Profile, ProfileKind};
use crate::start::StartError;

/// **The modules `profile` chooses**: the stable ones and the experimental
/// ones `profile.experimental` turns on; of those, the ones
/// `profile.venues` names (all where it names none), less those
/// `profile.exclude_venues` names.
pub(crate) fn chosen(modules: Vec<Module>, profile: &Profile) -> Result<Vec<Module>, StartError> {
    let answers = |name: &str| modules.iter().any(|m| m.venue().info().answers_to(name));
    let named = |info: &Info, names: &[String]| names.iter().any(|name| info.answers_to(name));
    let unknown = |key: &'static str, names: &[String]| {
        names
            .iter()
            .find(|name| !answers(name))
            .map(|name| StartError::Setting {
                key,
                why: format!("{name} is no venue of this build"),
            })
    };
    if let Some(e) = unknown("profile.venues", profile.venues.as_deref().unwrap_or(&[])) {
        return Err(e);
    }
    if let Some(e) = unknown("profile.exclude_venues", &profile.exclude_venues) {
        return Err(e);
    }
    if let Some(e) = unknown("profile.experimental", &profile.experimental) {
        return Err(e);
    }
    // An experimental module is in the build only where it is turned on.
    let off = |m: &Module| m.is_experimental() && !named(m.venue().info(), &profile.experimental);
    if let Some(m) = modules.iter().find(|m| {
        off(m)
            && profile
                .venues
                .as_deref()
                .is_some_and(|names| named(m.venue().info(), names))
    }) {
        return Err(StartError::Setting {
            key: "profile.venues",
            why: format!(
                "{} is experimental, off unless profile.experimental names it",
                m.venue().info().name
            ),
        });
    }
    let modules: Vec<Module> = modules.into_iter().filter(|m| !off(m)).collect();
    if profile.venues.is_none() && profile.exclude_venues.is_empty() {
        return Ok(modules);
    }
    let kept: Vec<Module> = modules
        .into_iter()
        .filter(|m| {
            let info = m.venue().info();
            profile
                .venues
                .as_deref()
                .is_none_or(|names| named(info, names))
                && !named(info, &profile.exclude_venues)
        })
        .collect();
    if kept.is_empty() {
        return Err(StartError::Setting {
            key: "profile.venues",
            why: "leaves no venue of this build".to_string(),
        });
    }
    Ok(kept)
}

/// **The names of the venues a router started on `modules` with
/// `profile` numbers, in their order**: those of the modules `chosen`
/// keeps, as [`crate::Router::venues`] lists them once it runs. What a
/// caller that names a step's venue by its place reads, worked out before
/// the router starts; empty where the choice stops the start.
pub fn chosen_names(modules: &[Module], profile: &Profile) -> Vec<&'static str> {
    chosen(modules.to_vec(), profile)
        .map(|kept| kept.iter().map(|m| m.venue().info().name).collect())
        .unwrap_or_default()
}

/// **The full profile's allowlists**: the mints both of a followed pool's
/// are among, and the pools followed, each in the order of the addresses;
/// an empty list lets everything in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allow {
    mints: Vec<Address>,
    pools: Vec<Address>,
}

/// **What a feed is asked for the accounts of `watch`**: its owner and its
/// first bytes. Its length is asked for only where it has no first bytes,
/// so that an account its program made longer is still written to the
/// router, which refuses its pool or prices it on the new bytes, and names
/// it ([`dad_index::Index::outgrown`]).
pub(crate) fn asked(watch: &Watch) -> OwnerFilter {
    let len = watch.len.filter(|_| watch.prefix.is_empty());
    OwnerFilter {
        owner: watch.owner,
        prefix: watch.prefix.to_vec(),
        len: len.and_then(|l| u32::try_from(l).ok()),
        at: None,
    }
}

impl Allow {
    /// The allowlists of `profile`, `None` where it names none or is not
    /// the full profile.
    pub(crate) fn of(profile: &Profile) -> Option<Arc<Allow>> {
        if profile.kind != ProfileKind::Full
            || (profile.mints.is_empty() && profile.pools.is_empty())
        {
            return None;
        }
        let sorted = |list: &[Address]| {
            let mut list = list.to_vec();
            list.sort_unstable();
            list
        };
        Some(Arc::new(Allow {
            mints: sorted(&profile.mints),
            pools: sorted(&profile.pools),
        }))
    }

    /// Whether a pool may trade `mint`.
    pub fn mint(&self, mint: &Address) -> bool {
        self.mints.is_empty() || self.mints.binary_search(mint).is_ok()
    }

    /// Whether the pool `key` is followed.
    pub fn pool(&self, key: &Address) -> bool {
        self.pools.is_empty() || self.pools.binary_search(key).is_ok()
    }

    /// **What the feed is asked for the pools**, in place of each venue's
    /// pools by owner: with pools, those by address; with mints, each
    /// venue's pools by owner and each mint's bytes where it scans, and
    /// what each mint derives by address. The rest of `registry`'s watches
    /// as they are.
    pub(crate) fn watch(&self, registry: &Registry, want: &mut Want) {
        let push = |want: &mut Want, filter: OwnerFilter| {
            if !want.owners.contains(&filter) {
                want.owners.push(filter);
            }
        };
        let key = |want: &mut Want, key: Address| {
            if !want.keys.contains(&key) {
                want.keys.push(key);
            }
        };
        for (venue, w) in registry.watches() {
            let filter = asked(w);
            if w.role != Role::Pool {
                push(want, filter);
                continue;
            }
            if !self.pools.is_empty() {
                continue;
            }
            for mint in &self.mints {
                for c in venue.derive(mint) {
                    key(want, c.pool);
                }
                let scans = venue.scan(mint);
                let len = w.len.and_then(|l| u32::try_from(l).ok());
                let mine = scans
                    .iter()
                    .filter(|s| s.program == w.owner && s.len == len);
                for scan in mine {
                    push(
                        want,
                        OwnerFilter {
                            at: Some((scan.at.0, scan.at.1.to_vec())),
                            ..filter.clone()
                        },
                    );
                }
            }
        }
        for pool in &self.pools {
            key(want, *pool);
        }
    }
}

/// **A venue held to the allowlists**: it derives, scans and names no
/// pool of a mint the lists leave out, and opens no pool they leave out.
pub struct Allowed {
    inner: &'static dyn Venue,
    allow: Arc<Allow>,
}

impl Allowed {
    fn admits(&self, named: &Named) -> bool {
        self.allow.mint(&named.mints[0]) && self.allow.mint(&named.mints[1])
    }

    fn candidates(&self, mint: &Address, found: Vec<Candidate>) -> Vec<Candidate> {
        if !self.allow.mint(mint) {
            return Vec::new();
        }
        found
            .into_iter()
            .filter(|c| self.allow.pool(&c.pool))
            .collect()
    }
}

/// What a pool the allowlists leave out is refused with.
const LEFT_OUT: Refusal = Refusal::Unsupported("a pool the profile's allowlists leave out");

impl Venue for Allowed {
    fn info(&self) -> &'static Info {
        self.inner.info()
    }
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        self.candidates(mint, self.inner.derive(mint))
    }
    fn successors(&self, coin: &Address) -> Vec<Candidate> {
        self.candidates(coin, self.inner.successors(coin))
    }
    fn successors_in(&self, coin: &Address, quote: &Address) -> Vec<Candidate> {
        if !self.allow.mint(quote) {
            return Vec::new();
        }
        self.candidates(coin, self.inner.successors_in(coin, quote))
    }
    fn vaults_owner(&self) -> Option<Address> {
        self.inner.vaults_owner()
    }
    fn tiers(&self, a: &Address, b: &Address) -> Vec<Candidate> {
        if !self.allow.mint(b) {
            return Vec::new();
        }
        self.candidates(a, self.inner.tiers(a, b))
    }
    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        self.inner.pool_of(role, data)
    }
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        self.inner.names(role, data).filter(|n| self.admits(n))
    }
    fn pairs(&self, data: &[u8]) -> u16 {
        self.inner.pairs(data)
    }
    fn names_pair(&self, role: Role, data: &[u8], pair: u16) -> Option<Named> {
        self.inner
            .names_pair(role, data, pair)
            .filter(|n| self.admits(n))
    }
    fn known(&self, mint: &Address) -> Vec<Address> {
        if !self.allow.mint(mint) {
            return Vec::new();
        }
        let mut found = self.inner.known(mint);
        found.retain(|pool| self.allow.pool(pool));
        found
    }
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        self.inner.trading(role, data)
    }
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        if self.allow.mint(mint) {
            self.inner.scan(mint)
        } else {
            Vec::new()
        }
    }
    /// Not where the pools are listed: each is followed by its address.
    fn census(&self) -> bool {
        self.allow.pools.is_empty() && self.inner.census()
    }
    fn swaps(&self) -> &'static [&'static [u8]] {
        self.inner.swaps()
    }
    fn is_swap(&self, data: &[u8]) -> bool {
        self.inner.is_swap(data)
    }
    fn unwritten(&self) -> Option<[usize; 3]> {
        self.inner.unwritten()
    }
    fn revision(&self) -> u32 {
        self.inner.revision()
    }
    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        if !self.allow.pool(&at.pool) {
            return Err(LEFT_OUT);
        }
        let pool = self.inner.open(at, accounts)?;
        let pair = pool.pair();
        if !self.allow.mint(&pair.base.mint) || !self.allow.mint(&pair.quote.mint) {
            return Err(LEFT_OUT);
        }
        Ok(pool)
    }
    fn row(&self) -> Row {
        self.inner.row()
    }
}

/// **`modules`, each venue held to `allow`** ([`Allowed`]). A router holds
/// its venues for the life of the process, as a build's are: each held
/// venue is made once a start and lives as long.
pub(crate) fn allowed(modules: Vec<Module>, allow: &Arc<Allow>) -> Vec<Module> {
    modules
        .into_iter()
        .map(|m| {
            let held: &'static Allowed = Box::leak(Box::new(Allowed {
                inner: m.venue(),
                allow: allow.clone(),
            }));
            m.with_venue(held)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_testkit::accounts::{address, Chain};
    use dad_testkit::vaults::VaultsSpec;
    use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};

    const SOL: Address = dad_token::address::WRAPPED_SOL_MINT;

    fn kit() -> Vec<Module> {
        vec![
            Module::new(&KIT_CURVE),
            Module::new(&KIT_VAULTS),
            Module::new(&KIT_WALK),
        ]
    }

    fn names(modules: &[Module]) -> Vec<&'static str> {
        modules.iter().map(|m| m.venue().info().name).collect()
    }

    fn profile(venues: Option<&[&str]>, exclude: &[&str]) -> Profile {
        let mut p = crate::Settings::default().profile;
        p.venues = venues.map(|v| v.iter().map(|s| s.to_string()).collect());
        p.exclude_venues = exclude.iter().map(|s| s.to_string()).collect();
        p
    }

    /// **The venues an instance chooses**, by any spelling: those named,
    /// less those left out; a name of no venue, or a choice of none, stops
    /// the start, named (red: the choice ignored, a name not checked).
    #[test]
    fn the_venues_chosen_are_named_and_less_those_left_out() {
        let all = names(&kit());
        assert_eq!(names(&chosen(kit(), &profile(None, &[])).unwrap()), all);
        let kept = chosen(kit(), &profile(None, &["kit curve"])).unwrap();
        assert_eq!(names(&kept), all[1..].to_vec());
        let only = chosen(
            kit(),
            &profile(Some(&["KitVaults", "Kit Walk"][..]), &["kitwalk"]),
        )
        .unwrap();
        assert_eq!(names(&only), vec![KIT_VAULTS.info().name]);
        for (p, key) in [
            (profile(Some(&["Nowhere"][..]), &[]), "profile.venues"),
            (profile(None, &["Nowhere"]), "profile.exclude_venues"),
            (
                profile(Some(&["Kit Walk"][..]), &["Kit Walk"]),
                "profile.venues",
            ),
        ] {
            match chosen(kit(), &p) {
                Err(StartError::Setting { key: k, .. }) => assert_eq!(k, key),
                other => panic!("{key}: {other:?}"),
            }
        }
    }

    /// **An experimental module left off takes no place**: the venues a
    /// router numbers are the modules [`chosen`] keeps, and
    /// [`chosen_names`] names them in that order, so a step named by its
    /// place is named as its own venue (red: every module given named, and
    /// each after the one left off under the name of the one before it).
    #[test]
    fn an_experimental_module_left_off_takes_no_place() {
        let modules = vec![
            Module::new(&KIT_CURVE),
            Module::new(&KIT_VAULTS).experimental(),
            Module::new(&KIT_WALK),
        ];
        let off = profile(None, &[]);
        assert_eq!(
            chosen_names(&modules, &off),
            vec![KIT_CURVE.info().name, KIT_WALK.info().name]
        );
        assert_eq!(
            chosen_names(&modules, &off),
            names(&chosen(modules.clone(), &off).unwrap())
        );
        let mut on = profile(None, &[]);
        on.experimental = vec!["kit vaults".to_string()];
        assert_eq!(chosen_names(&modules, &on), names(&modules));
        // A choice that stops the start names nothing.
        assert!(chosen_names(&modules, &profile(Some(&["Nowhere"][..]), &[])).is_empty());
    }

    fn allow(mints: &[Address], pools: &[Address]) -> Arc<Allow> {
        let mut p = crate::Settings::default().profile;
        p.mints = mints.to_vec();
        p.pools = pools.to_vec();
        Allow::of(&p).expect("an allowlist")
    }

    fn registry(allow: &Arc<Allow>) -> Registry {
        let held = allowed(kit(), allow);
        Registry::new(held.iter().map(Module::venue)).unwrap()
    }

    /// **The feed is asked for the pools the lists let in**: with mints,
    /// each venue's pools by owner and, where it scans, by each mint's
    /// bytes at each place, and the pools a listed mint derives by
    /// address, never a venue's pools by owner alone; with pools, those
    /// by address and no venue's pools by owner; what is no pool as
    /// before (red: the owner's whole subscription kept, a mint's bytes
    /// not asked).
    #[test]
    fn the_feed_is_asked_for_the_pools_the_lists_let_in() {
        let coin = address("allowed coin");
        let lists = allow(&[SOL, coin], &[]);
        let mut want = Want::default();
        lists.watch(&registry(&lists), &mut want);
        let vaults = KIT_VAULTS.info().watch[0];
        let of_vaults: Vec<&OwnerFilter> = want
            .owners
            .iter()
            .filter(|f| f.owner == vaults.owner)
            .collect();
        assert!(!of_vaults.is_empty());
        assert!(of_vaults.iter().all(|f| f.at.is_some()), "{of_vaults:?}");
        for mint in [SOL, coin] {
            for scan in KIT_VAULTS.scan(&mint) {
                assert!(
                    of_vaults
                        .iter()
                        .any(|f| f.at == Some((scan.at.0, scan.at.1.to_vec()))),
                    "{mint}"
                );
            }
        }
        for c in KIT_VAULTS.derive(&coin) {
            assert!(want.keys.contains(&c.pool));
        }
        let pool = address("the allowed pool");
        let lists = allow(&[], &[pool]);
        let mut want = Want::default();
        lists.watch(&registry(&lists), &mut want);
        assert_eq!(want.keys, vec![pool]);
        let pools: Vec<_> = kit()
            .iter()
            .flat_map(|m| m.venue().info().watch.iter())
            .filter(|w| w.role == Role::Pool)
            .collect();
        for w in pools {
            let by_owner =
                |f: &OwnerFilter| f.owner == w.owner && f.prefix == w.prefix && f.at.is_none();
            assert!(
                !want.owners.iter().any(by_owner),
                "the pools of {} by owner",
                w.owner
            );
        }
        let filter = OwnerFilter {
            owner: vaults.owner,
            prefix: Vec::new(),
            len: None,
            at: Some((2, coin.to_bytes().to_vec())),
        };
        let mut data = vec![0u8; 40];
        data[2..34].copy_from_slice(&coin.to_bytes());
        assert!(filter.takes(&vaults.owner, &data));
        data[2] ^= 1;
        assert!(!filter.takes(&vaults.owner, &data), "another mint");
    }

    /// **A pool the lists leave out is never opened**: one of a mint not
    /// listed, or not a listed pool, is refused, and its account names no
    /// pair; a mint not listed derives and scans nothing (red: a venue's
    /// own answer passed through).
    #[test]
    fn a_pool_the_lists_leave_out_is_never_opened() {
        let (yes, no) = (address("listed coin"), address("unlisted coin"));
        let mut chain = Chain::new();
        let listed = VaultsSpec::canonical(yes, [1_000, 1_000]);
        let unlisted = VaultsSpec::canonical(no, [1_000, 1_000]);
        listed.put(&mut chain);
        unlisted.put(&mut chain);
        let lists = allow(&[SOL, yes], &[]);
        let held = Allowed {
            inner: &KIT_VAULTS,
            allow: lists,
        };
        assert!(held.open(&listed.candidate(), &chain).is_ok());
        assert!(matches!(
            held.open(&unlisted.candidate(), &chain),
            Err(Refusal::Unsupported(_))
        ));
        assert!(held.derive(&no).is_empty() && held.scan(&no).is_empty());
        assert!(!held.derive(&yes).is_empty());
        let data = |spec: &VaultsSpec| match Accounts::get(&chain, &spec.key) {
            dad_venue::Held::Present(account) => account.data,
            _ => panic!("the pool"),
        };
        assert!(held.names(Role::Pool, &data(&listed)).is_some());
        assert!(held.names(Role::Pool, &data(&unlisted)).is_none());
        let only = Allowed {
            inner: &KIT_VAULTS,
            allow: allow(&[], &[unlisted.key]),
        };
        assert!(only.open(&listed.candidate(), &chain).is_err());
        assert!(only.open(&unlisted.candidate(), &chain).is_ok());
    }

    /// **What a module may leave to the trait is the module's**, held to
    /// the lists: the pools a curve migrates into in its own quote, that
    /// its pools are listed once at the start, and where a swap names a
    /// pool it does not write (red: the trait's defaults, so a venue of
    /// few pools was not listed, a pool never written never learned of,
    /// a corrected module taken for the one before, and a curve's next pool
    /// not looked for).
    #[test]
    fn what_a_module_may_leave_to_the_trait_is_the_modules() {
        struct Few;
        impl Venue for Few {
            fn info(&self) -> &'static Info {
                KIT_VAULTS.info()
            }
            fn successors_in(&self, coin: &Address, quote: &Address) -> Vec<Candidate> {
                let spec = VaultsSpec::new(address("the next pool"), *coin, *quote, [1, 1]);
                vec![spec.candidate()]
            }
            fn census(&self) -> bool {
                true
            }
            fn is_swap(&self, data: &[u8]) -> bool {
                data == [7]
            }
            fn unwritten(&self) -> Option<[usize; 3]> {
                Some([1, 2, 3])
            }
            fn revision(&self) -> u32 {
                3
            }
            fn open(&self, at: &Candidate, a: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
                KIT_VAULTS.open(at, a)
            }
            fn row(&self) -> Row {
                KIT_VAULTS.row()
            }
        }
        let (yes, no) = (address("listed coin"), address("unlisted coin"));
        let held = |allow| Allowed { inner: &Few, allow };
        let venue = held(allow(&[SOL, yes], &[]));
        assert!(venue.census());
        assert!(venue.is_swap(&[7]) && !venue.is_swap(&[7, 7]));
        assert_eq!(venue.unwritten(), Some([1, 2, 3]));
        assert_eq!(venue.revision(), 3);
        assert_eq!(venue.successors_in(&yes, &SOL).len(), 1);
        assert!(venue.successors_in(&no, &SOL).is_empty());
        assert!(venue.successors_in(&yes, &no).is_empty());
        let other = held(allow(&[], &[address("another pool")]));
        assert!(other.successors_in(&yes, &SOL).is_empty());
        assert!(!other.census(), "a program read whole for the pools listed");
    }
}
