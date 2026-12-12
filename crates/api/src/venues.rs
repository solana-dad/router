//! **`GET /venues`, as a pure function**: one row a module, in the order
//! the modules were given, its keys in the order they have always been
//! written and the new ones after `oracle`.
//!
//! A row is made of two halves:
//!
//! - what the module says of its venue ([`Info`]), the same on every
//!   router: `dex`, the label routes carry and `includeDex` takes, through
//!   the build's dialect; `programId`; `pricing` from how the venue prices
//!   ([`Kind`]); `onchainExactOut` from the sides the program pins its
//!   output on ([`PinsOutput`]); `aliases`, `depth`, `split` and
//!   `exactOut` as the venue states them ([`Words`](dad_venue::Words)),
//!   else its own aliases, and the words of its kind and of how its module
//!   inverts a swap ([`Inverse`]); `provedBuilds`, the builds of its
//!   program it was proved on;
//! - what the router knows of it now ([`Facts`]): whether its steps go on
//!   the wire inside a route, are built at all and are served, why not,
//!   the age a state may have, the pools it indexes and holds, what the
//!   self-check measured of its quotes against the chain's fills, whether
//!   the program deployed is a build it was proved on, how its steps are
//!   built, and what the self-check says of the pools the chain trades on
//!   it.
//!
//! The words are those clients have always read: `vault_cp`, `curve`,
//! `walk`, `observed`; `vault_balances`, `financials`, `tick_walk`,
//! `bin_walk`, `observed`; `closed_form`, `numeric`, `opaque_inverse`;
//! `both`, `buy_only`, `none`; `independent`, `shared_vault`, `walk`,
//! `curve`, `unmeasured`. A venue states the words its kind does not
//! give, and every public module states today's (held in `dad-modules`'
//! tests). Two words are new, for what no venue said before: `sell_only`,
//! a program that pins its output only when it sells, and the depth
//! `walk`, of a walking venue that does not say what it walks.

use dad_venue::{Info, Inverse, Kind, PinsOutput};

use crate::dialect::Dialect;
use crate::shapes::{Oracle, VenueRow, VenuesBody};

/// **What the router knows of a venue now**: the half of its row that is
/// not its module's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// Its steps may go inside a route of the `swap` program: the deploy's
    /// config has a live row for it.
    pub wire_safe: bool,
    /// Its swaps are built.
    pub buildable: bool,
    /// Its quotes are served.
    pub servable: bool,
    /// Why its swaps are not built, where they are not.
    pub declined: Option<String>,
    pub max_age_slots: u64,
    pub indexed_pools: u64,
    /// What the self-check measured of its quotes against the chain's
    /// fills.
    pub oracle: Oracle,
    /// The deployed program is a build the module was proved on; `None`
    /// before it was read.
    pub verified: Option<bool>,
    /// How its steps are built: in a route, or alone.
    pub build: Option<String>,
    /// What the self-check says of the pools the chain trades on it.
    pub routable: Option<String>,
    /// The pools held.
    pub pools: Option<u64>,
}

/// How the venue prices, by its kind.
pub const fn pricing(kind: Kind) -> &'static str {
    match kind {
        Kind::Vaults => "vault_cp",
        Kind::Curve => "curve",
        Kind::Walk => "walk",
        Kind::Observed => "observed",
    }
}

/// Where the depth a quote reads is, by the venue's kind.
pub const fn depth(kind: Kind) -> &'static str {
    match kind {
        Kind::Vaults => "vault_balances",
        Kind::Curve => "financials",
        Kind::Walk => "walk",
        Kind::Observed => "observed",
    }
}

/// How two routes of a split through the venue's pools are priced, by
/// its kind.
pub const fn split(kind: Kind) -> &'static str {
    match kind {
        Kind::Vaults => "independent",
        Kind::Curve => "curve",
        Kind::Walk => "walk",
        Kind::Observed => "unmeasured",
    }
}

/// How the module prices a pinned output.
pub const fn exact_out(inverse: Inverse) -> &'static str {
    match inverse {
        Inverse::Closed => "closed_form",
        Inverse::Numeric => "numeric",
    }
}

/// The sides the program pins its output on.
pub const fn onchain_exact_out(pins: PinsOutput) -> &'static str {
    match (pins.buy, pins.sell) {
        (true, true) => "both",
        (true, false) => "buy_only",
        (false, true) => "sell_only",
        (false, false) => "none",
    }
}

/// **A venue's row**: its module's half from `info`, the router's from
/// `facts`, the label through `dialect`.
pub fn row(info: &Info, facts: &Facts, dialect: &dyn Dialect) -> VenueRow {
    VenueRow {
        dex: dialect.venue_label(info).to_string(),
        aliases: info
            .words
            .aliases
            .unwrap_or(info.aliases)
            .iter()
            .map(|alias| alias.to_string())
            .collect(),
        program_id: info.program.to_string(),
        pricing: pricing(info.kind).to_string(),
        depth: info.words.depth.unwrap_or(depth(info.kind)).to_string(),
        exact_out: info
            .words
            .exact_out
            .unwrap_or(exact_out(info.inverse))
            .to_string(),
        onchain_exact_out: onchain_exact_out(info.pins_output).to_string(),
        split: info.words.split.unwrap_or(split(info.kind)).to_string(),
        wire_safe: facts.wire_safe,
        buildable: facts.buildable,
        servable: facts.servable,
        declined: facts.declined.clone(),
        max_age_slots: facts.max_age_slots,
        indexed_pools: facts.indexed_pools,
        oracle: facts.oracle.clone(),
        verified: facts.verified,
        build: facts.build.clone(),
        proved_builds: (!info.proved.is_empty()).then(|| {
            info.proved
                .iter()
                .map(|build| build.sha256.iter().map(|b| format!("{b:02x}")).collect())
                .collect()
        }),
        routable: facts.routable.clone(),
        pools: facts.pools,
    }
}

/// **`/venues`' body**: a row a module, in the order given.
pub fn body<'a>(
    venues: impl IntoIterator<Item = (&'a Info, &'a Facts)>,
    dialect: &dyn Dialect,
) -> VenuesBody {
    VenuesBody {
        venues: venues
            .into_iter()
            .map(|(info, facts)| row(info, facts, dialect))
            .collect(),
    }
}

/// The body's bytes. A body of strings, numbers and switches always
/// writes.
pub fn to_vec(body: &VenuesBody) -> Vec<u8> {
    serde_json::to_vec(body).unwrap_or_default()
}
