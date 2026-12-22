//! **What a twin answers wrong**: eleven of the wrong answers the
//! contract's checks catch, each with the check that catches it. The
//! checks catch more than these (a leg that names another signer, a quote
//! that answers an amount of zero, a spot answer of two rates, and so
//! on): a twin is here for each answer a caller of the contract leans on
//! (what a descriptor promises, what a pool's bytes say, what its price
//! is), and another is added the same way.
//!
//! A twin is a kit venue with one wrong ([`crate::KitCurve::twin`],
//! [`crate::KitVaults::twin`], [`crate::KitWalk::twin`]): everything else
//! it answers is its honest venue's, its number and its names too, so that
//! it stands where its venue stands in a test. Each venue lists the wrongs
//! its checks catch on it (`TWINS`): a wrong its account gives no way to
//! tell is not in its list (a curve that names no pair cannot name the
//! wrong one).

use dad_venue::{Decline, Leg, LegReq, Mode, Named, Quoted, Refusal, Scan};

/// One wrong answer a twin gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wrong {
    /// An exact-out leg is answered the other way from what the
    /// descriptor says: built where the venue does not pin, declined where
    /// it does.
    PinsElsewhere,
    /// An exact-out query is answered the other way from what the pool
    /// says it quotes (`Pool::quotes_exact_out`): `unsupported` where it
    /// says it quotes one, and a refusal of another kind where it says it
    /// does not.
    QuotesElsewhere,
    /// A leg for another wallet pays into the trader's own account.
    PaysTheTrader,
    /// A leg does not name the vaults the pool's account names.
    HidesVault,
    /// `names` gives the pair the other way round, quote then base.
    SwapsMints,
    /// `names` gives nothing for an account that carries both mints.
    NoNames,
    /// `trading` says nothing of a pool the venue opens.
    NoTrading,
    /// `trading` says a pool that trades does not.
    SaysStopped,
    /// `scan` finds no pool.
    NoScan,
    /// The spot rate leaves the venue's fee out.
    FeeLeftOut,
    /// The spot answer is refused for an amount the pool cannot fill, as a
    /// quote of it is.
    SpotByDepth,
}

/// The check of `dad_venue::check` that catches a [`Wrong`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Check {
    /// `check::descriptor`.
    Descriptor,
    /// `check::bytes`.
    Bytes,
    /// `check::spot`, or `check::spot_net` across a mint that withholds.
    Spot,
}

impl Wrong {
    pub const ALL: [Wrong; 11] = [
        Wrong::PinsElsewhere,
        Wrong::QuotesElsewhere,
        Wrong::PaysTheTrader,
        Wrong::HidesVault,
        Wrong::SwapsMints,
        Wrong::NoNames,
        Wrong::NoTrading,
        Wrong::SaysStopped,
        Wrong::NoScan,
        Wrong::FeeLeftOut,
        Wrong::SpotByDepth,
    ];

    /// The check that catches it.
    pub const fn check(self) -> Check {
        match self {
            Wrong::PinsElsewhere
            | Wrong::QuotesElsewhere
            | Wrong::PaysTheTrader
            | Wrong::HidesVault => Check::Descriptor,
            Wrong::SwapsMints
            | Wrong::NoNames
            | Wrong::NoTrading
            | Wrong::SaysStopped
            | Wrong::NoScan => Check::Bytes,
            Wrong::FeeLeftOut | Wrong::SpotByDepth => Check::Spot,
        }
    }

    /// Words of the errors the check returns for it, whichever way the
    /// request is: each of its errors says one of them.
    pub const fn says(self) -> &'static [&'static str] {
        match self {
            Wrong::PinsElsewhere => &["exact-out leg"],
            Wrong::QuotesElsewhere => &[
                "the pool says exact-out is quoted here, and the query is unsupported",
                "an exact-out query is unsupported where the pool says it is not quoted",
            ],
            Wrong::PaysTheTrader => &["a leg for another wallet"],
            Wrong::HidesVault => &["and its leg does not name it"],
            Wrong::SwapsMints => &["the account names the pair"],
            Wrong::NoNames => &["the venue names no pair from it"],
            Wrong::NoTrading => &["the venue does not say from its account whether"],
            Wrong::SaysStopped => &["says it does not trade"],
            Wrong::NoScan => &["no scan of that mint finds it"],
            Wrong::FeeLeftOut => &["A rate with a fee left out"],
            // Where the pool quotes the amount the other way, the check
            // says first that a pool that prices a swap has a price.
            Wrong::SpotByDepth => &[
                "depends on the pool's state alone",
                "the pool has no spot answer",
            ],
        }
    }

    /// `true` where `error`, of the check that catches the wrong, is the
    /// one it gives for it ([`Wrong::says`]).
    pub fn caught_in(self, error: &str) -> bool {
        self.says().iter().any(|words| error.contains(words))
    }
}

/// What `names` answers, with the wrong of a twin.
pub(crate) fn names(wrong: Option<Wrong>, named: Option<Named>) -> Option<Named> {
    match (wrong, named) {
        (Some(Wrong::NoNames), _) => None,
        (Some(Wrong::SwapsMints), Some(Named { mints, vaults })) => Some(Named {
            mints: [mints[1], mints[0]],
            vaults: [vaults[1], vaults[0]],
        }),
        (_, named) => named,
    }
}

/// What `trading` answers, with the wrong of a twin.
pub(crate) fn trading(wrong: Option<Wrong>, trades: Option<bool>) -> Option<bool> {
    match wrong {
        Some(Wrong::SaysStopped) => trades.map(|_| false),
        Some(Wrong::NoTrading) => None,
        _ => trades,
    }
}

/// What `quote` answers, with the wrong of a twin.
pub(crate) fn quote(
    wrong: Option<Wrong>,
    mode: Mode,
    quoted: Result<Quoted, Refusal>,
) -> Result<Quoted, Refusal> {
    match (wrong, mode, quoted) {
        (Some(Wrong::QuotesElsewhere), Mode::ExactOut, Err(Refusal::Unsupported(_))) => {
            Err(Refusal::NoDepth)
        }
        (Some(Wrong::QuotesElsewhere), Mode::ExactOut, _) => Err(Refusal::Unsupported(
            "a twin that does not quote what it says it quotes",
        )),
        (_, _, quoted) => quoted,
    }
}

/// What `scan` answers, with the wrong of a twin.
pub(crate) fn scan(wrong: Option<Wrong>, scans: Vec<Scan>) -> Vec<Scan> {
    match wrong {
        Some(Wrong::NoScan) => Vec::new(),
        _ => scans,
    }
}

/// The fee the spot rate is taken at, with the wrong of a twin.
pub(crate) fn spot_fee(wrong: Option<Wrong>, fee_bps: u16) -> u16 {
    match wrong {
        Some(Wrong::FeeLeftOut) => 0,
        _ => fee_bps,
    }
}

/// `true` where a twin refuses a spot answer as the quote of its amount is
/// refused for depth.
pub(crate) fn spot_by_depth(
    wrong: Option<Wrong>,
    quoted: impl FnOnce() -> Option<Refusal>,
) -> bool {
    wrong == Some(Wrong::SpotByDepth) && quoted() == Some(Refusal::NoDepth)
}

/// **What `leg` answers, with the wrong of a twin**: `build` is the honest
/// leg of a request, and `vaults` the vaults the pool's account names.
pub(crate) fn leg(
    wrong: Option<Wrong>,
    req: &LegReq,
    vaults: &[dad_venue::Address],
    build: impl Fn(&LegReq) -> Result<Leg, Decline>,
) -> Result<Leg, Decline> {
    match wrong {
        Some(Wrong::PinsElsewhere) if req.mode == Mode::ExactOut => match build(req) {
            Ok(_) => Err(Decline::ExactOutShape("a twin that declines where it pins")),
            Err(Decline::ExactOutShape(_)) => build(&LegReq {
                mode: Mode::ExactIn,
                ..*req
            })
            .map(|leg| Leg {
                amount_in_at: None,
                amount_in_mask: None,
                ..leg
            }),
            Err(other) => Err(other),
        },
        Some(Wrong::PaysTheTrader) if req.pays_another_wallet() => build(&LegReq {
            recipient: req.trader,
            ..*req
        }),
        Some(Wrong::HidesVault) => build(req).map(|mut leg| {
            leg.swap
                .accounts
                .retain(|meta| !vaults.contains(&meta.pubkey));
            leg
        }),
        _ => build(req),
    }
}
