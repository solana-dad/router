//! **The `swap` program's instruction**: a route's legs as the steps the
//! program runs, and the account table they index.
//!
//! The program knows no venue. It knows the rows of its deploy's config,
//! and a step may invoke a program only through its live row
//! ([`SwapConfig::row`]). The instruction names its accounts by index: `[0]`
//! the payer, its one signer, `[1]` the config, read only, then each
//! account the legs name, once, in the order they name them ([`Table`]).
//! Each step carries its venue's instruction as the module built it, and
//! two patches the program writes before it calls the venue: what the step
//! before delivered, at [`dad_venue::Leg::amount_in_at`] (`RUNNING_IN`,
//! XORed with [`dad_venue::Leg::amount_in_mask`] where the venue reads its
//! amount masked), and the leg's floor where the row of the **chain's** config allows a
//! minimum there (`HOP_MIN_OUT`). The value each patch expects is read
//! back from the bytes the module wrote, never computed again. Between
//! two legs that do not chain, the program's own wrap or unwrap of the
//! payer's wrapped SOL; and each step's rate, the quote's, which the
//! program holds the leg to.
//!
//! What the wallet may gain and lose is the claims' ([`crate::claims`]).
//! The bytes are written by `dad-wire`'s encoder, which parses them back
//! and runs the program's own static checks before they leave
//! (see [`checked`]): what comes out is an instruction the
//! program takes, or a decline with the name of the program's error.
//!
//! [`build`](crate::build) writes it for the routes it builds;
//! [`encode_swap`] writes it for a caller that builds the transaction
//! around it itself, from legs it built, with the same code.

use std::borrow::Cow;
use std::num::NonZeroU64;

use dad_token::address::{SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{AccountMeta, Address, Instruction, Leg, VenueId};
use dad_wire::budget::{WireShape, CU_MODEL};
use dad_wire::config::{ConfigView, VenueRow};
use dad_wire::consts::{
    CAP_INTRA_CPI_CUSTODY, CONFIG_LAYOUT_VERSION, EXT_DEFAULT_ACCOUNT_STATE, EXT_TRANSFER_HOOK,
    MAX_ACCOUNTS, MAX_STEPS, MAX_STEP_DATA, N_SLOTS_MAX, SYSVAR_INSTRUCTIONS, TA_STATE_FROZEN,
};
use dad_wire::encode::{StepSpec, SwapBuilder};
use dad_wire::error::SwapError;
use dad_wire::wire::{AcctMeta, Patch, Pred, SwapView};

use crate::claims::{self, Boundary};
use crate::{Declined, Deploy, PAYER_RENT_CAP};
use dad_token::pda::Atas;

/// **The deploy's config, as the program reads it**: of the length and the
/// layout this build writes for. The rows, the ceilings of the fee and of
/// the slack, the Token-2022 mask and the pause are the chain's: a build
/// that wrote from any other rows would sign what the program refuses.
///
/// Read it from the config account's bytes as the chain holds them
/// ([`SwapConfig::read`]); [`encode_swap`] writes from it, and its
/// accessors say what a caller checks before it builds a route: whether
/// the program runs at all ([`paused`](SwapConfig::paused)), which venues
/// it calls ([`row`](SwapConfig::row), [`rows`](SwapConfig::rows)), the
/// most fee and slack it takes, and the Token-2022 mints it refuses at an
/// end of a route ([`denies_mint`](SwapConfig::denies_mint)).
#[derive(Clone, Copy)]
pub struct SwapConfig<'a> {
    pub(crate) deploy: &'a Deploy,
    pub(crate) view: ConfigView<'a>,
}

impl<'a> SwapConfig<'a> {
    /// The config of `deploy`, or why this build does not read it: a
    /// length or a layout version other than the ones it writes for.
    pub fn read(deploy: &'a Deploy) -> Result<SwapConfig<'a>, Declined> {
        let view = ConfigView::new(&deploy.config_data).ok_or(Declined::RouterConfig(
            "the config does not have the length this build reads",
        ))?;
        if view.layout_version() != CONFIG_LAYOUT_VERSION {
            return Err(Declined::RouterConfig(
                "the config has a layout this build does not read",
            ));
        }
        Ok(SwapConfig { deploy, view })
    }

    /// The deploy the config is of.
    pub fn deploy(&self) -> &'a Deploy {
        self.deploy
    }

    /// The program runs no route: every `swap` instruction fails.
    pub fn paused(&self) -> bool {
        self.view.paused()
    }

    /// The most integrator fee, in basis points, the program takes.
    pub fn max_fee_bps(&self) -> u16 {
        self.view.max_fee_bps()
    }

    /// The most slack, in basis points, an instruction may declare; a
    /// higher slippage is written as this.
    pub fn max_slack_bps(&self) -> u16 {
        self.view.max_slack_bps()
    }

    /// The Token-2022 extensions the program refuses on a mint at an end
    /// of a route, one bit each by the extension's number.
    pub fn t22_denied_ext(&self) -> u64 {
        self.view.t22_denied_ext()
    }

    /// The program takes a fee only for its fee authority
    /// ([`fee_authority`](SwapConfig::fee_authority)).
    pub fn fee_pinned(&self) -> bool {
        self.view.fee_pinned()
    }

    /// The wallet a fee goes to where the config pins it.
    pub fn fee_authority(&self) -> Address {
        Address::new_from_array(*self.view.fee_authority())
    }

    /// Every `swap` instruction is held to the instruction guard: what
    /// else the transaction writes of the payer's accounts goes before it,
    /// but for the closes that return wrapped SOL to the payer.
    pub fn guarded(&self) -> bool {
        guarded(self)
    }

    /// **The row a step on `program` for `venue` runs through**, and its
    /// slot.
    pub fn row(&self, program: &Address, venue: VenueId) -> Option<(u8, VenueRow)> {
        row_of(self, program, venue)
    }

    /// **The config's live rows**, each with its slot, in the order of
    /// the slots: a row a step may run through or not ([`row`](Self::row)
    /// says which).
    pub fn rows(&self) -> impl Iterator<Item = (u8, VenueRow)> + 'a {
        let view = self.view;
        let n = usize::from(view.n_slots()).min(N_SLOTS_MAX);
        (0..n).filter_map(move |slot| {
            let row = view.row(slot)?;
            if row.is_tombstone() {
                return None;
            }
            Some((u8::try_from(slot).ok()?, row.to_row()))
        })
    }

    /// **A mint the program refuses at an end of a route**
    /// (`MintExtensionDenied`), from its account's bytes: an extension of
    /// the config's mask, a transfer hook only where a program is set, a
    /// default state only where it is frozen. A mint whose extensions do
    /// not read is refused, as the program refuses it; a mint of the
    /// classic token program carries none.
    pub fn denies_mint(&self, data: &[u8]) -> bool {
        denies(data, self.view.t22_denied_ext())
    }
}

/// [`SwapConfig::denies_mint`] on a mask.
pub(crate) fn denies(data: &[u8], mask: u64) -> bool {
    let Ok(extensions) = dad_token::mint::extensions(data) else {
        return false;
    };
    for entry in extensions {
        let Ok((kind, value)) = entry else {
            return true;
        };
        if kind >= 64 || mask & (1u64 << kind) == 0 {
            continue;
        }
        let denied = match kind {
            EXT_TRANSFER_HOOK => value
                .get(32..64)
                .is_none_or(|program| program.iter().any(|&b| b != 0)),
            EXT_DEFAULT_ACCOUNT_STATE => value.first().is_none_or(|&s| s == TA_STATE_FROZEN),
            _ => true,
        };
        if denied {
            return true;
        }
    }
    false
}

/// **The live row of `program`** in the deploy's config, and its slot: the
/// one the program's prelude finds for that id, where it is the row of the
/// venue numbered `id`. A program with no live row, whose row says it
/// holds funds between calls (which the program refuses to run), or whose
/// row carries another number (the program would tag the step with it),
/// has none.
pub(crate) fn row_of(
    config: &SwapConfig<'_>,
    program: &Address,
    id: VenueId,
) -> Option<(u8, VenueRow)> {
    let slot = config.view.slot_of(&program.to_bytes())?;
    let row = config.view.row(slot)?.to_row();
    if row.caps & CAP_INTRA_CPI_CUSTODY != 0 || row.venue_id != id.0 {
        return None;
    }
    Some((u8::try_from(slot).ok()?, row))
}

/// **Whether the deploy holds a route to the instruction guard**: every
/// `swap` instruction, unless its config turns the guard off. A guarded
/// instruction is the transaction's last write to the wallet's accounts
/// but for the closes that return wrapped SOL to the payer and another
/// `swap` of the deploy: what else a transaction does to them, a tip among
/// them, goes before it.
pub(crate) fn guarded(config: &SwapConfig<'_>) -> bool {
    !config.view.ix_guard_off()
}

/// **What the guard costs for the instructions after a guarded `swap`**:
/// it reads each of them ([`CU_MODEL`]'s `ix_guard_per_sibling`); the
/// rest of its cost is the instruction's own ([`envelope_units`]).
pub(crate) fn scan_units(guarded: bool, after: usize) -> u32 {
    if !guarded {
        return 0;
    }
    let units = CU_MODEL
        .ix_guard(after as u64)
        .saturating_sub(CU_MODEL.ix_guard(0));
    u32::try_from(units).unwrap_or(u32::MAX)
}

/// **The instruction's accounts**, each once, in the order they are first
/// named; at most [`MAX_ACCOUNTS`]. An account is written where any step
/// writes it, but the config, which is never.
pub(crate) struct Table {
    metas: Vec<AccountMeta>,
}

impl Table {
    pub fn new(payer: Address, config: Address) -> Table {
        let mut metas = Vec::with_capacity(MAX_ACCOUNTS);
        metas.push(AccountMeta::new(payer, true));
        metas.push(AccountMeta::new_readonly(config, false));
        Table { metas }
    }

    /// The index of `key`, added where it is not there yet.
    pub fn push(&mut self, key: Address, writable: bool) -> Result<u8, Declined> {
        if let Some(at) = self.metas.iter().position(|meta| meta.pubkey == key) {
            if writable && at != 1 {
                self.metas[at].is_writable = true;
            }
            // At most 64 places: it fits a byte.
            return Ok(at as u8);
        }
        if self.metas.len() >= MAX_ACCOUNTS {
            return Err(Declined::WireLimit);
        }
        self.metas.push(if writable {
            AccountMeta::new(key, false)
        } else {
            AccountMeta::new_readonly(key, false)
        });
        Ok((self.metas.len() - 1) as u8)
    }

    pub fn index_of(&self, key: &Address) -> Option<u8> {
        self.metas
            .iter()
            .position(|meta| meta.pubkey == *key)
            .map(|at| at as u8)
    }
}

/// **A leg of a route, as the `swap` program runs it**: the venue's own
/// instruction as its module or the caller built it, where its input
/// amount sits in it, the accounts it takes from and pays into, and the
/// amounts it was priced at.
#[derive(Debug, Clone)]
pub struct SwapLeg<'a> {
    /// The venue the leg is on: the config's row for its program must
    /// carry this number.
    pub venue: VenueId,
    /// The program the venue's instruction invokes.
    pub program: Address,
    /// The venue's instruction's accounts, in its order.
    pub accounts: &'a [AccountMeta],
    /// The venue's instruction's data. Owned bytes are moved into the
    /// step; borrowed ones are copied.
    pub data: Cow<'a, [u8]>,
    /// Where the input amount sits in `data`, a little-endian `u64`
    /// ([`Leg::amount_in_at`]): the program writes there what the step
    /// before delivered (`RUNNING_IN`, the route's seed on the first leg),
    /// and the leg's floor where its row allows one (`HOP_MIN_OUT`).
    /// `None` sends the data as written.
    pub amount_in_at: Option<u16>,
    /// The mask the venue reads its input amount through
    /// ([`Leg::amount_in_mask`]): the program writes `amount ^ mask` at
    /// `amount_in_at` (`RUNNING_IN` with XOR). `None` writes it plain.
    pub amount_in_mask: Option<u64>,
    /// The atoms of one lot of the input, where the number at
    /// `amount_in_at` is of lots (`dad_venue::Pool::amount_in_divisor`): the
    /// program writes what reaches the leg divided by it. The pool says it
    /// and not the leg, so [`SwapLeg::of`] leaves it `None`.
    pub amount_in_divisor: Option<NonZeroU64>,
    /// The account the leg takes from: the payer's token account of its
    /// input, or the payer itself where the input is native SOL.
    pub source: Address,
    /// The account the leg pays into: the recipient's token account of its
    /// output on the last leg, the payer's elsewhere, or the payer itself
    /// where the output is native SOL.
    pub destination: Address,
    /// What the leg was priced to take...
    pub amount_in: u64,
    /// ...and to deliver for it: the program holds the leg to this rate,
    /// within the route's slack.
    pub amount_out: u64,
    /// The most lamports the leg's instruction takes from the payer as
    /// rent inside the `swap` instruction ([`Leg::rent_in_swap`]): what the
    /// payer may lose besides the route's amounts, and, on a leg that pays
    /// native SOL, what its rate is net of.
    pub rent_in_swap: u64,
}

impl<'a> SwapLeg<'a> {
    /// A place for a leg, filled before it is read.
    pub(crate) fn empty() -> SwapLeg<'a> {
        SwapLeg {
            venue: VenueId(0),
            program: Address::default(),
            accounts: &[],
            data: Cow::Borrowed(&[]),
            amount_in_at: None,
            amount_in_mask: None,
            amount_in_divisor: None,
            source: Address::default(),
            destination: Address::default(),
            amount_in: 0,
            amount_out: 0,
            rent_in_swap: 0,
        }
    }

    /// The leg a venue's module built ([`dad_venue::Pool::leg`]), on
    /// `venue`, priced at `amount_in` for `amount_out`.
    pub fn of(venue: VenueId, leg: &'a Leg, amount_in: u64, amount_out: u64) -> SwapLeg<'a> {
        SwapLeg {
            venue,
            program: leg.swap.program_id,
            accounts: &leg.swap.accounts,
            data: Cow::Borrowed(&leg.swap.data),
            amount_in_at: leg.amount_in_at,
            amount_in_mask: leg.amount_in_mask,
            amount_in_divisor: None,
            source: leg.source,
            destination: leg.destination,
            amount_in,
            amount_out,
            rent_in_swap: leg.rent_in_swap(),
        }
    }
}

/// **What the route spends**: the seed of the first leg, and what the
/// source may lose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spend {
    /// Exactly this much, `[-A, -A]`.
    Exactly(u64),
    /// At most this much, `[-A, 0]`: the first leg is given it, and may
    /// take less (a leg that pins its output, or a curve that fills short).
    AtMost(u64),
}

/// **One end of a route**: its mint and the mint's token program, which
/// the program derives the end's associated account with, and the mint's
/// bytes where the caller holds them, which the config's Token-2022 mask
/// is held to. A native end (the leg there takes or pays the payer's own
/// lamports) is told by its leg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct End<'a> {
    pub mint: Address,
    pub token_program: Address,
    pub mint_data: Option<&'a [u8]>,
}

/// **The integrator's fee on a [`SwapRoute`]**: the account it is paid
/// into, the wallet that account is of, its basis points, and whether it
/// is taken from the input or the output. (A [`Request`](crate::Request)'s
/// fee is a [`Fee`](crate::Fee), whose account the build derives.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapFee {
    pub account: Address,
    pub wallet: Address,
    pub bps: u16,
    pub on_input: bool,
}

/// **Why no route takes a fee on its output from the account of a wallet
/// that does not sign.** The request alone says it: a caller that searches
/// refuses it before the search.
pub const FEE_FROM_ANOTHER_WALLET: Declined =
    Declined::PlatformFee("a fee on the output is not taken from another wallet's account");

/// **An account in the middle of a route**: the payer's token account of
/// a mint one leg delivers and the next spends. The program holds it never
/// to go down; `fresh` says it is empty before the route (the transaction
/// creates it), which the program then checks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Intermediate {
    pub account: Address,
    pub fresh: bool,
}

impl Intermediate {
    /// `owner`'s associated account of `mint`; `None` where there is none.
    pub fn ata(
        owner: &Address,
        mint: &Address,
        token_program: &Address,
        fresh: bool,
    ) -> Option<Intermediate> {
        Some(Intermediate {
            account: dad_token::pda::ata(owner, token_program, mint)?,
            fresh,
        })
    }
}

/// **A route for [`encode_swap`]**: everything its `swap` instruction is
/// written from but the legs.
#[derive(Debug, Clone, Copy)]
pub struct SwapRoute<'a> {
    /// The one signer, who pays and trades.
    pub payer: Address,
    /// The wallet the output goes to: the payer, or another wallet, whose
    /// associated account of the output the last leg pays into.
    pub recipient: Address,
    pub input: End<'a>,
    pub output: End<'a>,
    pub spend: Spend,
    /// The least the destination gains: the route's floor.
    pub min_out: u64,
    /// The slack each leg's rate is held to, in basis points; at most the
    /// config's ([`SwapConfig::max_slack_bps`]).
    pub slippage_bps: u32,
    /// The floor holds after the rent the legs take inside the
    /// instruction, where an end is native: a cycle's profit floor
    /// ([`crate::cycle_floor`]). Otherwise a native end's claim lets that
    /// rent through.
    pub strict: bool,
    pub fee: Option<SwapFee>,
    /// The accounts in the middle of the route, each once.
    pub intermediates: &'a [Intermediate],
}

/// **The `swap` instruction of a route whose legs the caller built**, as
/// [`build`](crate::build) writes it for its own: the same table, steps,
/// patches, rates and claims, from the chain's config.
///
/// The rules, each the build's own:
///
/// - the program is not paused, and every leg's program has a live row
///   in the config carrying its venue's number (`venue_not_allowed`);
/// - one to [`crate::MAX_STEPS`] legs, each priced at something, each
///   leg's source the account the leg before paid into, or the payer's
///   wrapped SOL account and the payer, which the program wraps or unwraps
///   between them;
/// - a leg that pays the payer's own lamports and takes rent from them in
///   its call is the last one; its rate is net of that rent;
/// - the payer may lose the rent the legs take inside the instruction, at
///   most [`PAYER_RENT_CAP`]; where an end is native its claim carries it,
///   and its floor is net of it unless the route is
///   [`strict`](SwapRoute::strict);
/// - an end that is not native is the associated account of its owner (the
///   payer at the input, the recipient at the output), which the program
///   checks; a Token-2022 mint there that the config denies is refused;
/// - a route back to its own account returns at least an atom of what it
///   spends;
/// - a fee within the config's ceiling, for its pinned authority where
///   it pins one, not paid into the account it is taken from, nor taken
///   from another wallet's;
/// - the instruction guard where the config asks for it, the slack at
///   most the config's, the farthest deadline the wire carries.
///
/// The bytes are parsed back and held to the program's static checks
/// before they are answered. The instruction's own compute is
/// [`crate::envelope_units`].
pub fn encode_swap(
    config: &SwapConfig<'_>,
    route: &SwapRoute<'_>,
    legs: &mut [SwapLeg<'_>],
) -> Result<Instruction, Declined> {
    encode_swap_in(config, route, legs, &mut Atas::passing())
}

/// [`encode_swap`] with the caller's memory of the associated accounts
/// derived: a caller that encodes on a hot path keeps one, and the
/// payer's, the recipient's and the intermediates' accounts of a mint seen
/// before are not derived again (a derivation is 6-50 µs).
pub fn encode_swap_in(
    config: &SwapConfig<'_>,
    route: &SwapRoute<'_>,
    legs: &mut [SwapLeg<'_>],
    addresses: &mut Atas,
) -> Result<Instruction, Declined> {
    if config.paused() {
        return Err(Declined::RouterConfig("the swap program is paused"));
    }
    let (Some(first), Some(last)) = (legs.first(), legs.last()) else {
        return Err(Declined::Unbuildable("a route of no step"));
    };
    if legs.len() > crate::MAX_STEPS {
        return Err(Declined::ProgramHopLimit);
    }
    if legs
        .iter()
        .any(|leg| leg.amount_in == 0 || leg.amount_out == 0)
    {
        return Err(Declined::Unbuildable("a step of nothing"));
    }
    if rent_before_another(
        legs.iter()
            .map(|leg| (leg.destination == route.payer, leg.rent_in_swap)),
    ) {
        return Err(Declined::Unbuildable(RENT_BEFORE_ANOTHER));
    }
    let source = Boundary {
        mint: route.input.mint,
        token_program: route.input.token_program,
        native: first.source == route.payer,
    };
    let destination = Boundary {
        mint: route.output.mint,
        token_program: route.output.token_program,
        native: last.destination == route.payer,
    };
    for (end, boundary) in [(&route.input, &source), (&route.output, &destination)] {
        if boundary.native || boundary.token_program != TOKEN_2022_PROGRAM {
            continue;
        }
        if end.mint_data.is_some_and(|data| config.denies_mint(data)) {
            return Err(Declined::Wire("MintExtensionDenied"));
        }
    }
    if let Some(fee) = &route.fee {
        fee_authority(config, &fee.wallet)?;
    }
    let (seed, source_box) = match route.spend {
        Spend::Exactly(amount) => (amount, (-boxed(amount)?, -boxed(amount)?)),
        Spend::AtMost(amount) => (amount, (-boxed(amount)?, 0)),
    };
    let in_swap = legs
        .iter()
        .fold(0u64, |sum, leg| sum.saturating_add(leg.rent_in_swap));
    let (swap, _) = encode(
        &mut Wire {
            config: *config,
            payer: route.payer,
            recipient: route.recipient,
            legs,
            seed,
            source_box,
            min_return: route.min_out,
            strict_return: route.strict,
            source,
            destination,
            fee: route.fee.map(|fee| (fee.account, fee.bps, fee.on_input)),
            intermediates: route.intermediates,
            allowance: in_swap.min(PAYER_RENT_CAP),
            slippage_bps: route.slippage_bps,
        },
        addresses,
        &|_| None,
        &|_| None,
    )?;
    Ok(swap)
}

/// What a deposit is as a claim's box, or why it is not one.
pub(crate) fn boxed(amount: u64) -> Result<i64, Declined> {
    i64::try_from(amount).map_err(|_| Declined::Wire("the deposit does not fit a claim's box"))
}

/// Why a route whose leg pays native SOL and takes rent in its call
/// before another leg is not built.
pub(crate) const RENT_BEFORE_ANOTHER: &str =
    "a native leg takes rent in its call before another leg";

/// **A leg that pays the payer's own lamports and takes rent from them in
/// its call, before another leg**: it delivers the leg after it less than
/// its step, by up to that rent, and the steps after it were priced on
/// the whole, so the route would end under its floor. Last in a route, its
/// rent lowers the floor instead. Each leg as whether it pays native SOL
/// and the rent it takes inside the instruction.
pub(crate) fn rent_before_another(legs: impl DoubleEndedIterator<Item = (bool, u64)>) -> bool {
    legs.rev()
        .skip(1)
        .any(|(native_out, rent)| native_out && rent > 0)
}

/// **The fee goes to the config's fee authority** where the config pins
/// it.
pub(crate) fn fee_authority(config: &SwapConfig<'_>, wallet: &Address) -> Result<(), Declined> {
    if config.view.fee_pinned() && wallet.to_bytes() != *config.view.fee_authority() {
        return Err(Declined::PlatformFee(
            "the deploy's config takes the fee only for its own fee authority",
        ));
    }
    Ok(())
}

/// **What a route's `swap` instruction is written from.**
pub(crate) struct Wire<'w, 'l> {
    pub config: SwapConfig<'w>,
    pub payer: Address,
    pub recipient: Address,
    pub legs: &'w mut [SwapLeg<'l>],
    /// The header's seed: what the first step is given.
    pub seed: u64,
    /// What the source may lose, `[lo, hi]`: `[-A, -A]` spends exactly the
    /// deposit, `[-M, 0]` at most the cap.
    pub source_box: (i64, i64),
    /// The floor of the destination.
    pub min_return: u64,
    /// The cycle delivers its floor even after rent paid inside the swap.
    pub strict_return: bool,
    pub source: Boundary,
    pub destination: Boundary,
    /// The account the fee is paid into, its basis points and its side.
    pub fee: Option<(Address, u16, bool)>,
    pub intermediates: &'w [Intermediate],
    /// The lamports the payer may lose inside the instruction to the rent
    /// the venues take in their calls ([`dad_venue::Leg::rent_in_swap`]),
    /// never to what a leg's `before` paid ahead.
    pub allowance: u64,
    pub slippage_bps: u32,
}

/// **The `swap` instruction of a route.**
pub(crate) fn encode(
    w: &mut Wire<'_, '_>,
    addresses: &mut Atas,
    len: &dyn Fn(&Address) -> Option<usize>,
    mint: &dyn Fn(&Address) -> Option<(Address, u64)>,
) -> Result<(Instruction, u32), Declined> {
    let mut table = Table::new(w.payer, w.config.deploy.config);
    // The program's deadline is not read from a clock the build does not
    // have: the farthest one the wire carries.
    let mut builder = SwapBuilder::new(w.seed, u32::MAX);
    let slack = u16::try_from(w.slippage_bps.min(10_000)).unwrap_or(10_000);
    builder.slack_budget_bps(slack.min(w.config.view.max_slack_bps()));
    let mut before: Option<Address> = None;
    for leg in w.legs.iter_mut() {
        if let Some(delivered) = before {
            if delivered != leg.source {
                builder.step(transition(
                    &mut table, w.payer, delivered, leg.source, addresses,
                )?);
            }
        }
        builder.step(venue_step(&mut table, leg, &w.config, w.payer)?);
        before = Some(leg.destination);
    }
    if builder.steps.len() > MAX_STEPS {
        return Err(Declined::Wire("more steps than the swap wire holds"));
    }
    claims::claims(&mut table, w, addresses, &mut builder)?;
    if let Some((account, bps, on_input)) = w.fee {
        if bps > w.config.view.max_fee_bps() {
            return Err(Declined::PlatformFee(
                "the deploy's config takes no fee this high",
            ));
        }
        let first = w.legs.first().ok_or(Declined::Wire("a route of no step"))?;
        let last = w.legs.last().ok_or(Declined::Wire("a route of no step"))?;
        let charged = if on_input {
            first.source
        } else {
            last.destination
        };
        let charges_another_wallet = table
            .index_of(&charged)
            .and_then(|at| builder.claims.iter().find(|claim| claim.acct_ix == at))
            .is_some_and(|claim| claim.is_recipient());
        if charges_another_wallet {
            return Err(FEE_FROM_ANOTHER_WALLET);
        }
        if account == charged {
            return Err(Declined::PlatformFee(
                "the fee is paid into the account it is taken from",
            ));
        }
        let at = table.push(account, true)?;
        builder.fee(bps, at, on_input);
    }
    // The guard (SPEC §9): on unless the deploy's config turns it off. The
    // program reads the Instructions sysvar, which the instruction names
    // last; the flag asks for the guard on a build that reads no such
    // config too, so the instruction says what it is held to.
    if guarded(&w.config) {
        table.push(Address::new_from_array(SYSVAR_INSTRUCTIONS), false)?;
        builder.ix_guard(true);
    }
    let (data, units) =
        checked(&builder, &table.metas, len, mint).map_err(|error| Declined::Wire(error.name()))?;
    Ok((
        Instruction {
            program_id: w.config.deploy.program,
            accounts: table.metas,
            data,
        },
        units,
    ))
}

/// Use the wire's encoder, parser and static checks. Compare the parsed
/// fields in place rather than allocating a second builder from them.
/// The parser enforces the wire's caps; equality rules out truncation or
/// loss of any field. On a failure use `try_build` to preserve the exact
/// error and its precedence, including representability before parsing.
fn checked(
    builder: &SwapBuilder,
    accounts: &[AccountMeta],
    len: &dyn Fn(&Address) -> Option<usize>,
    mint: &dyn Fn(&Address) -> Option<(Address, u64)>,
) -> Result<(Vec<u8>, u32), SwapError> {
    // Don't allocate an outsize wire even on the failure path.
    if builder
        .steps
        .iter()
        .all(|step| step.data.len() <= MAX_STEP_DATA)
    {
        let bytes = builder.encode_unchecked();
        if let Some(view) = SwapView::parse(&bytes, accounts.len())
            .ok()
            .filter(|view| view.check_static().is_ok() && round_trips(builder, view))
        {
            let units = count_envelope(&view, accounts, len, mint);
            return Ok((bytes, units));
        }
    }
    let bytes = builder.try_build(accounts.len())?;
    let view = SwapView::parse(&bytes, accounts.len())?;
    let units = count_envelope(&view, accounts, len, mint);
    Ok((bytes, units))
}

/// The same equality as `SwapBuilder::from_view(view) == *builder`.
fn round_trips(builder: &SwapBuilder, view: &SwapView<'_>) -> bool {
    let SwapBuilder {
        ops_ver,
        flags,
        fee_bps,
        fee_acct_ix,
        slack_budget_bps,
        deadline_unix,
        amount_in,
        claims,
        lits,
        steps,
    } = builder;
    (
        *ops_ver,
        *flags,
        *fee_bps,
        *fee_acct_ix,
        *slack_budget_bps,
        *deadline_unix,
        *amount_in,
    ) == (
        view.ops_ver(),
        view.flags(),
        view.fee_bps(),
        view.fee_acct_ix(),
        view.slack_budget_bps(),
        view.deadline_unix(),
        view.amount_in(),
    ) && claims.iter().copied().eq(view.claims())
        && lits.iter().eq(view.lits())
        && steps.len() == usize::from(view.n_steps())
        && steps.iter().zip(view.steps()).all(|(built, parsed)| {
            let StepSpec {
                kind,
                src_ix,
                dst_ix,
                metas,
                rate_num_raw,
                rate_den_raw,
                patches,
                preds,
                data,
            } = built;
            (*kind, *src_ix, *dst_ix, *rate_num_raw, *rate_den_raw)
                == (
                    parsed.kind,
                    parsed.src_ix,
                    parsed.dst_ix,
                    parsed.rate_num_raw,
                    parsed.rate_den_raw,
                )
                && data.as_slice() == parsed.data
                && metas
                    .iter()
                    .copied()
                    .eq(parsed.metas.iter().map(|&b| AcctMeta::from_byte(b)))
                && patches.iter().copied().eq(parsed.patches())
                && preds.iter().copied().eq(parsed.preds())
        })
}

/// **A leg as a step**: the venue's program and the accounts of its call,
/// each with its bits, the patches, the rate.
///
/// A leg's account written in its own instruction is written in the step,
/// but for the venue's own program among them: an optional account the
/// venue's instruction leaves out is named by the venue's program id, and
/// written it would make the message ask for an executable in write. An
/// account that signs is the payer or the route is declined: the program
/// signs for no one.
fn venue_step(
    table: &mut Table,
    leg: &mut SwapLeg<'_>,
    config: &SwapConfig<'_>,
    payer: Address,
) -> Result<StepSpec, Declined> {
    let (slot, row) =
        row_of(config, &leg.program, leg.venue).ok_or(Declined::VenueNotAllowed(leg.venue))?;
    let program = table.push(leg.program, false)?;
    // A step names at most as many accounts as the table holds.
    let mut metas = [AcctMeta::new(0, false, false); MAX_ACCOUNTS];
    if leg.accounts.len() > MAX_ACCOUNTS {
        return Err(Declined::WireLimit);
    }
    for (place, meta) in metas.iter_mut().zip(leg.accounts) {
        let writable = meta.is_writable && meta.pubkey != leg.program;
        let at = table.push(meta.pubkey, writable)?;
        if meta.is_signer && at != 0 {
            return Err(Declined::Wire(
                "a venue's account signs and is not the payer",
            ));
        }
        *place = AcctMeta::new(at, writable, meta.is_signer);
    }
    let metas = &metas[..leg.accounts.len()];
    let source = table
        .index_of(&leg.source)
        .ok_or(Declined::Wire("a leg's source is not among its accounts"))?;
    let destination = table.index_of(&leg.destination).ok_or(Declined::Wire(
        "a leg's destination is not among its accounts",
    ))?;
    let mut step = StepSpec::venue(slot, source, destination, program, metas, &[]);
    // Owned bytes move into the step; only borrowed ones are copied.
    step.data = match std::mem::take(&mut leg.data) {
        Cow::Owned(data) => data,
        Cow::Borrowed(data) => data.to_vec(),
    };
    if let Some(at) = leg.amount_in_at {
        // A masked amount is written masked, and one in lots divided: the
        // patch's `expect` is what the data holds there unmasked, as the
        // program reads it.
        let mut running_in = Patch::running_in(at, 0);
        if let Some(divisor) = leg.amount_in_divisor {
            running_in = running_in.div(divisor.get());
        }
        if let Some(mask) = leg.amount_in_mask {
            running_in = running_in.xor(mask);
        }
        step.patch_from_data(running_in);
        if let Some(floor) = floor_at(&row, &step.data, at) {
            step.patch_from_data(Patch::hop_min_out(floor, 0));
        }
    }
    // The rate is the quote's, also on a pinned first leg, which delivers
    // its margin over it. On a native output the program measures the
    // payer's lamports, which pay in the same call the rent the venue
    // takes: the rate is net of it, and of nothing the leg's `before`
    // paid ahead of the call.
    let rent = if leg.destination == payer {
        leg.rent_in_swap
    } else {
        0
    };
    let out = leg.amount_out.saturating_sub(rent);
    if rent > 0 && out == 0 {
        return Err(Declined::Wire(
            "a native leg delivers less than the rent its call takes",
        ));
    }
    if step.rate_amounts(out, leg.amount_in).is_none() {
        return Err(Declined::Wire("a leg has no rate"));
    }
    Ok(step)
}

/// **Where the row lets the program write the leg's floor** on these
/// bytes: the first active rule that admits a minimum at its offset with
/// the running input patched at `amount_at`, neither touching what the
/// rule reads. `None`: no floor patch, and the leg's defence is the rate
/// the program holds it to after the call.
pub(crate) fn floor_at(row: &VenueRow, data: &[u8], amount_at: u16) -> Option<u16> {
    row.active_rules()
        .iter()
        .find(|rule| rule.admits_min_out(data, rule.min_off, [amount_at, rule.min_off]))
        .map(|rule| rule.min_off)
}

/// **Between two legs that do not chain**: the payer's wrapped SOL
/// unwrapped where the next leg starts from the payer's lamports, and
/// wrapped where the leg before delivered to them. Anything else does not
/// chain, and is declined.
fn transition(
    table: &mut Table,
    payer: Address,
    delivered: Address,
    next: Address,
    addresses: &mut Atas,
) -> Result<StepSpec, Declined> {
    let (wrapped, _) = addresses
        .ata(&payer, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT)
        .ok_or(Declined::Wire("the payer has no wrapped SOL account"))?;
    if next == payer && delivered == wrapped {
        let account = table.push(delivered, true)?;
        let token = table.push(TOKEN_PROGRAM, false)?;
        return Ok(StepSpec::unwrap_wsol(account, token));
    }
    if delivered == payer && next == wrapped {
        let account = table.push(next, true)?;
        let system = table.push(SYSTEM_PROGRAM, false)?;
        let token = table.push(TOKEN_PROGRAM, false)?;
        return Ok(StepSpec::wrap_sol(account, system, token));
    }
    Err(Declined::Wire(
        "two legs do not chain, and the gap is not wrapped SOL",
    ))
}

/// What the model counts for an account of a call whose length is not
/// held, in units of 250 bytes: 10 KiB. It is almost always a token
/// account the transaction creates, of 165 bytes.
const UNKNOWN_ACCOUNT_UNITS: u64 = 40;

/// The extensions a Token-2022 mint whose bytes are not held is counted
/// with.
const UNKNOWN_MINT_EXTENSIONS: u64 = 8;

/// The passes over the parsed wire the program makes besides the one the
/// model counts.
const PASSES: u64 = 2;

/// What the model of the program's own compute is given on top of what it
/// counts: the measured gap between it and the program on shapes the
/// model was not fitted on.
pub const ENVELOPE_RESERVE: u32 = 5_000;

/// **The compute of the `swap` instruction itself**: everything it burns
/// but its venues' calls, which the legs declare. The program's model
/// (`dad_wire::budget::CU_MODEL`) on the instruction as written: the
/// parse and the passes over it, the prelude, each claim's gate (and a
/// Token-2022 mint's extensions, which the gate walks), each step's call
/// with the bytes of the accounts it hands on, the epilogue and the event,
/// and [`ENVELOPE_RESERVE`]; where the instruction asks for the guard,
/// the guard's reading of the `after` instructions that follow it in the
/// transaction.
///
/// `len` is the length of an account the caller holds; `mint` the owner
/// of a mint the caller holds and how many extensions its bytes carry.
/// An instruction that does not parse is the most there is.
pub fn envelope_units(
    ix: &Instruction,
    after: usize,
    len: &dyn Fn(&Address) -> Option<usize>,
    mint: &dyn Fn(&Address) -> Option<(Address, u64)>,
) -> u32 {
    let Ok(view) = dad_wire::wire::parse(&ix.data, ix.accounts.len()) else {
        return dad_tx::budget::COMPUTE_UNITS_MOST;
    };
    count_envelope(&view, &ix.accounts, len, mint)
        .saturating_add(scan_units(view.ix_guard(), after))
}

/// For each step, the size of the `JIT` group it is a candidate of (0
/// outside one) and whether the group is shared by sixteenths: candidates
/// on the same two legs, one after another, not all constant products.
fn jit_groups(view: &SwapView<'_>) -> Vec<(u64, bool)> {
    let steps: Vec<_> = view.steps().collect();
    let mut out = vec![(0u64, false); steps.len()];
    let mut k = 0;
    while k < steps.len() {
        let jit = |s: &dad_wire::wire::Step<'_>| if s.n_preds > 0 { s.jit() } else { None };
        let Some(first) = jit(&steps[k]) else {
            k += 1;
            continue;
        };
        let mut end = k + 1;
        let mut all_cp = first.kernel == dad_wire::consts::JIT_KERNEL_CP;
        while end < steps.len()
            && end - k < dad_wire::consts::MAX_JIT_MEMBERS
            && steps[end].src_ix == steps[k].src_ix
            && steps[end].dst_ix == steps[k].dst_ix
        {
            let Some(j) = jit(&steps[end]) else {
                break;
            };
            all_cp &= j.kernel == dad_wire::consts::JIT_KERNEL_CP;
            end += 1;
        }
        for slot in &mut out[k..end] {
            *slot = ((end - k) as u64, !all_cp);
        }
        k = end;
    }
    out
}

fn count_envelope(
    view: &SwapView<'_>,
    accounts: &[AccountMeta],
    len: &dyn Fn(&Address) -> Option<usize>,
    mint: &dyn Fn(&Address) -> Option<(Address, u64)>,
) -> u32 {
    let key = |at: u8| accounts.get(usize::from(at)).map(|meta| meta.pubkey);
    let shape = WireShape::of(view);
    let written = accounts.iter().filter(|meta| meta.is_writable).count() as u64;
    let gates = view.claims().filter(|claim| claim.has_ata_gate()).count() as u64;
    let mut units = CU_MODEL
        .parse(shape)
        .saturating_add(CU_MODEL.pass(shape).saturating_mul(PASSES))
        .saturating_add(shape.claims.saturating_mul(CU_MODEL.pass_per_claim))
        .saturating_add(CU_MODEL.prelude(accounts.len() as u64, written, gates))
        .saturating_add(CU_MODEL.epilogue(written))
        .saturating_add(CU_MODEL.event(shape.steps));
    for (mint_at, _) in view.claims().filter_map(|claim| claim.ata) {
        units = units.saturating_add(match key(mint_at).and_then(|m| mint(&m)) {
            Some((owner, _)) if owner != TOKEN_2022_PROGRAM => 0,
            Some((_, extensions)) => CU_MODEL.t22_gate(extensions),
            None => CU_MODEL.t22_gate(UNKNOWN_MINT_EXTENSIONS),
        });
    }
    let groups = jit_groups(view);
    for (k, step) in view.steps().enumerate() {
        let (members, shared) = groups.get(k).copied().unwrap_or((0, false));
        let predicates: u64 = step
            .preds()
            .map(|predicate| match predicate {
                Pred::PriceLimit { .. } => CU_MODEL.pred_price_limit,
                Pred::Impact { .. } => CU_MODEL.pred_impact,
                Pred::DataChanged { len, .. } => CU_MODEL.pred_data_changed(u64::from(len)),
                Pred::Jit(j) => {
                    let (read, quote) = match j.kernel {
                        dad_wire::consts::JIT_KERNEL_CL => {
                            (CU_MODEL.pred_jit_cl, CU_MODEL.jit_quote_cl)
                        }
                        dad_wire::consts::JIT_KERNEL_BINS => {
                            (CU_MODEL.pred_jit_bins, CU_MODEL.jit_quote_bins)
                        }
                        _ => (CU_MODEL.pred_jit, CU_MODEL.jit_quote),
                    };
                    if shared {
                        read.saturating_add(
                            quote.saturating_mul(dad_wire::budget::CuModel::jit_quotes(members)),
                        )
                    } else {
                        read
                    }
                }
            })
            .sum();
        let handed: u64 = step
            .cpi_metas()
            .iter()
            .map(|&byte| {
                match key(AcctMeta::from_byte(byte).index()).and_then(|account| len(&account)) {
                    Some(bytes) => bytes as u64 / CU_MODEL.cpi_bytes_per_unit,
                    None => UNKNOWN_ACCOUNT_UNITS,
                }
            })
            .sum();
        units = units.saturating_add(CU_MODEL.step(
            step.metas.len() as u64,
            u64::from(step.n_patches),
            predicates,
            step.data.len() as u64,
            handed,
        ));
    }
    if view.ix_guard() {
        units = units.saturating_add(CU_MODEL.ix_guard(0));
    }
    if view.emit_cu() {
        units = units.saturating_add(CU_MODEL.emit_cu);
    }
    u32::try_from(units)
        .unwrap_or(u32::MAX)
        .saturating_add(ENVELOPE_RESERVE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_round_trip_matches_the_checked_encoder() {
        let accounts: [_; MAX_ACCOUNTS] =
            std::array::from_fn(|_| AccountMeta::new(Address::default(), false));
        let no_len = |_: &Address| None;
        let no_mint = |_: &Address| None;
        for seed in 0..64u8 {
            let entropy = std::array::from_fn::<_, 96, _>(|at| {
                seed.wrapping_mul(17)
                    .wrapping_add((at as u8).wrapping_mul(131))
            });
            let builder = SwapBuilder::from_entropy(&entropy);
            let check =
                |b: &SwapBuilder| checked(b, &accounts, &no_len, &no_mint).map(|(bytes, _)| bytes);
            let expected = builder.try_build(accounts.len()).expect("a valid wire");
            assert_eq!(check(&builder), Ok(expected));

            let mut bad = builder.clone();
            bad.no_fee();
            bad.fee_bps = 1; // Lost by encoding; those fields aren't on this wire.
            assert!(SwapView::parse(&bad.encode_unchecked(), accounts.len()).is_ok());
            assert_eq!(check(&bad), Err(SwapError::MalformedWire));

            let mut bad = builder.clone();
            bad.slack_budget_bps = dad_wire::consts::MAX_SLACK_BPS_CAP + 1;
            assert!(SwapView::parse(&bad.encode_unchecked(), accounts.len()).is_ok());
            assert_eq!(check(&bad), Err(SwapError::SlackTooHigh));

            let mut bad = builder;
            bad.steps[0].metas[0] = AcctMeta::new(64, false, false);
            // The unrepresentable meta takes precedence over a parse error.
            bad.deadline_unix = 0;
            assert_eq!(check(&bad), Err(SwapError::AccountIndexOutOfRange));
        }
    }
}
