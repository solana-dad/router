//! A pool's state as a feed publishes it: the pool frame, as JSON.
//!
//! A frame says what one instruction did to one pool: the state after it (in
//! atoms), the state before it when the transaction shows it, the trade, the
//! fees, and the pool's static part (its closure). A reader holding frames can
//! quote and build without the pool's accounts.
//!
//! This crate owns the envelope (which pool, where in the chain, what kind of
//! change). What is inside belongs to the venue's module ([`Parts`]). Read a
//! notification as [`Frames`], then turn each frame into its venue's own type
//! with [`PoolFrame::typed`].
//!
//! # Guarantees
//!
//! - `pos = [slot, txIndex, seq]` is a chain coordinate: a frame applies only
//!   over a smaller `pos` of the same pool, whatever the order of arrival.
//! - Nothing is converted: no UI amounts, no prices. Atoms are decimal strings
//!   ([`Atoms`], [`Big`], [`SignedAtoms`]).
//! - A field the transaction does not carry is declared missing
//!   ([`Exact::Not`], or a `null` `closureHash`), never guessed.
//!
//! # Limits
//!
//! - A frame of a venue this build does not register still reads, but its
//!   parts stay raw text ([`Untyped`]): it can be skipped or passed on byte for
//!   byte, not quoted.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use std::collections::BTreeMap;
use std::fmt::Debug;

use dad_venue::Address;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;

mod num;

pub use num::{Atoms, Big, SignedAtoms};

/// The `v` of every frame. An unknown field is ignored by a reader; a change
/// a reader cannot ignore takes a new `v`, and a frame of another `v` does
/// not read.
pub const FRAME_VERSION: u8 = 2;

/// Reads `v`, and refuses a version this crate does not speak: its fields
/// may mean something else.
fn version<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    match u8::deserialize(d)? {
        FRAME_VERSION => Ok(FRAME_VERSION),
        other => Err(D::Error::custom(format_args!(
            "frame version {other}: this reader speaks {FRAME_VERSION}"
        ))),
    }
}

/// **What a venue puts inside a frame**: the shapes of its state, of the
/// state before, of its fees and of its closure. A module implements it for
/// a type of its own and reads its frames as `PoolFrame<ThatType>`. The
/// type itself is a name and holds nothing: an empty `enum` with the
/// derives below is enough. A venue whose frames never carry a part gives
/// it the type [`Never`].
pub trait Parts: Clone + Debug + PartialEq + Eq {
    /// The venue's identifier, as its module declares it
    /// ([`Info::name`](dad_venue::Info::name)): the `venue` of its frames.
    const VENUE: &'static str;
    /// The pool's state after the instruction.
    type State: Clone + Debug + PartialEq + Eq + Serialize + DeserializeOwned;
    /// The state before it, where the transaction carries it in the clear.
    type Pre: Clone + Debug + PartialEq + Eq + Serialize + DeserializeOwned;
    /// The fees the instruction charged.
    type Fees: Clone + Debug + PartialEq + Eq + Serialize + DeserializeOwned;
    /// The pool's static part: what a leg needs that does not move with
    /// trading. A reader ignores a field of it that it does not know.
    type Closure: Clone + Debug + PartialEq + Eq + Serialize + DeserializeOwned;
}

/// A part a venue's frames never carry.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Never {}

/// **A part as it travelled**: its JSON text, byte for byte. Two are equal
/// when their text is.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(transparent)]
pub struct Raw(Box<RawValue>);

impl Raw {
    /// The part's JSON text.
    pub fn text(&self) -> &str {
        self.0.get()
    }

    /// The part in the shape a module reads it in.
    pub fn read<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_str(self.text())
    }

    /// The text a part of a typed frame is written as.
    pub fn of<T: Serialize>(part: &T) -> Result<Raw, serde_json::Error> {
        serde_json::value::to_raw_value(part).map(Raw)
    }
}

impl PartialEq for Raw {
    fn eq(&self, other: &Raw) -> bool {
        self.text() == other.text()
    }
}

impl Eq for Raw {}

/// The parts of a frame before anyone knows the venue: the text they
/// arrived as. A frame read this way is written back byte for byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Untyped {}

impl Parts for Untyped {
    /// Any venue.
    const VENUE: &'static str = "";
    type State = Raw;
    type Pre = Raw;
    type Fees = Raw;
    type Closure = Raw;
}

/// What a frame says.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The state after a swap, with its `trade`.
    Swap,
    /// A deposit, withdrawal or claim that moved the reserves; no `trade`.
    Liquidity,
    /// A new pool: its initial state, absent where the create does not fix
    /// it, and its closure, whose hash is `null` where the create does not
    /// name all of it.
    Create,
    /// `active`, `disabled`, `complete` or `migrated`.
    Status,
    /// A field of the pool's closure changed, named in `set`; no state. The
    /// new `closure` and its hash when the feed held the pool's last
    /// closure; else no closure, a `null` hash and only the mints the
    /// instruction names.
    Config,
    /// The pool is not to be quoted until a frame with a state, or a new
    /// snapshot.
    Invalidate,
    /// Frames were lost: read the snapshot again.
    Gap,
    /// An abandoned slot.
    Dead,
    /// Under backpressure only the last state per pool was kept.
    Lag,
    /// The first notification of a subscription, with the origin.
    Hello,
}

impl Kind {
    /// `true` for the kinds of a frame that names a pool ([`PoolFrame`]);
    /// `false` for `gap`, `dead`, `lag` and `hello` ([`ControlFrame`]).
    pub const fn names_a_pool(self) -> bool {
        match self {
            Kind::Swap
            | Kind::Liquidity
            | Kind::Create
            | Kind::Status
            | Kind::Config
            | Kind::Invalidate => true,
            Kind::Gap | Kind::Dead | Kind::Lag | Kind::Hello => false,
        }
    }
}

/// `[slot, txIndex, seq]`: the order of the chain. `seq` is the position of
/// the instruction in the execution trace (outer and inner in the order the
/// runtime ran them).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pos(pub u64, pub u32, pub u16);

impl Pos {
    /// `slot << 32 | txIndex << 12 | seq`: one integer that orders as `pos`
    /// does. `None` when a field does not fit (a slot of 2^32 or more, a
    /// txIndex of 2^20 or more, a seq of 2^12 or more): a caller refuses and
    /// counts, it never truncates.
    pub const fn packed(self) -> Option<u64> {
        let Pos(slot, tx, seq) = self;
        if slot >= 1 << 32 || tx >= 1 << 20 || seq >= 1 << 12 {
            return None;
        }
        Some(slot << 32 | (tx as u64) << 12 | seq as u64)
    }
}

/// `[outer, inner]`, `inner = -1` for an outer instruction. Informative
/// only.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ix(pub u16, pub i16);

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SwapMode {
    ExactIn,
    ExactOut,
}

/// The swap the instruction made, in atoms. It is also a test vector:
/// quoting the state before with `inAmount` gives `outAmount`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Trade {
    pub input_mint: String,
    pub output_mint: String,
    pub in_amount: Atoms,
    pub out_amount: Atoms,
    pub swap_mode: SwapMode,
}

/// Why a field of the frame is not exact.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ExactReason {
    /// The venue exposes only a delta: the field is a chain from a seed.
    Chain,
    /// The fee tier depends on something the transaction does not show.
    FeeTier,
    /// An earlier touch of an account in the same transaction, whose balance
    /// at that point cannot be rebuilt.
    IntraTx,
}

/// `true`, or the fields that are not exact and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exact {
    Yes,
    Not {
        missing: Vec<String>,
        reason: ExactReason,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum ExactRepr {
    Flag(bool),
    Not {
        missing: Vec<String>,
        reason: ExactReason,
    },
}

impl Serialize for Exact {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Exact::Yes => ExactRepr::Flag(true),
            Exact::Not { missing, reason } => ExactRepr::Not {
                missing: missing.clone(),
                reason: *reason,
            },
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for Exact {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match ExactRepr::deserialize(d)? {
            ExactRepr::Flag(true) => Ok(Exact::Yes),
            ExactRepr::Flag(false) => Err(serde::de::Error::custom(
                "exact is true or an object that names what is missing",
            )),
            ExactRepr::Not { missing, reason } => Ok(Exact::Not { missing, reason }),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum PoolStatus {
    Active,
    Disabled,
    Complete,
    Migrated,
}

/// Where a pool went when it migrated: the venue's identifier and the new
/// pool.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct MigratedTo {
    pub venue: String,
    pub pool: String,
}

/// Why a pool is not to be quoted (`kind: "invalidate"`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum InvalidReason {
    LogTruncated,
    InconsistentLog,
    InconsistentBalances,
    UnknownLayout,
    UnknownConfig,
    MissingConfig,
    ChainBroken,
}

/// The `venue` of a frame read as `PoolFrame<P>`: `P`'s own, or any for
/// [`Untyped`].
fn venue_of<'de, P: Parts, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let venue = String::deserialize(d)?;
    if P::VENUE.is_empty() || venue == P::VENUE {
        Ok(venue)
    } else {
        Err(D::Error::custom(format_args!(
            "a frame of {venue}, read as one of {}",
            P::VENUE
        )))
    }
}

/// A frame that names a pool: `swap`, `liquidity`, `create`, `status`,
/// `config`, `invalidate`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", bound = "")]
pub struct PoolFrame<P: Parts = Untyped> {
    #[serde(deserialize_with = "version")]
    pub v: u8,
    pub kind: Kind,
    /// The venue's identifier, as its module declares it
    /// ([`Info::name`](dad_venue::Info::name)). A frame of another venue
    /// does not read as `PoolFrame<P>`.
    #[serde(deserialize_with = "venue_of::<P, _>")]
    pub venue: String,
    pub pos: Pos,
    pub ix: Ix,
    pub signature: String,
    pub pool: String,
    /// Absent (`""` here) only on a pool `config` without a closure, for a
    /// side its instruction does not name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_mint: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub quote_mint: String,
    /// `Clock.unix_timestamp` of the frame's slot, as an event of that slot
    /// or its block carried it, else of the latest earlier slot known;
    /// never a local clock; `null` when none.
    pub chain_time: Option<i64>,
    /// The frame's slot minus the slot whose time `chainTime` is; 0 for its
    /// own slot. Only with a `chainTime`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_age_slots: Option<u64>,
    pub pre: Option<P::Pre>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trade: Option<Trade>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<P::State>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fees: Option<P::Fees>,
    /// 16 hex digits over the venue, the pool and the closure
    /// ([`closure_hash`]), the same for every producer; `null` when the
    /// transaction does not carry the whole closure.
    pub closure_hash: Option<String>,
    /// Present on `create`, on a pool `config` where the producer held the
    /// pool's closure, and when the hash differs from the last one the
    /// producer emitted for the pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closure: Option<P::Closure>,
    /// On a pool `config`: the closure's fields that changed, by their names
    /// in `closure`, and their new values. A `config` without `closure` is
    /// applied by the venue's module to the closure a reader holds of the
    /// pool from a smaller `pos`, and hashed again; a reader that holds none
    /// ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<BTreeMap<String, String>>,
    pub exact: Exact,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<PoolStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated_to: Option<MigratedTo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mint_created: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<InvalidReason>,
}

/// A frame that does not read as its venue's.
#[derive(Debug)]
pub enum TypeError {
    /// The frame names another venue than the one asked.
    Venue,
    /// A part of the frame is not the shape the venue's module reads.
    Shape(serde_json::Error),
}

impl std::fmt::Display for TypeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TypeError::Venue => f.write_str("the frame is of another venue"),
            TypeError::Shape(e) => write!(f, "a part of the frame does not read: {e}"),
        }
    }
}

impl std::error::Error for TypeError {}

fn each<A, B, E>(part: Option<A>, f: impl FnOnce(A) -> Result<B, E>) -> Result<Option<B>, E> {
    part.map(f).transpose()
}

impl PoolFrame<Untyped> {
    /// **The frame as the module of its venue reads it**: the envelope as
    /// it is, each part in the venue's own shape, read from its text by the
    /// same reader that reads a `PoolFrame<P>` directly.
    pub fn typed<P: Parts>(self) -> Result<PoolFrame<P>, TypeError> {
        if self.venue != P::VENUE {
            return Err(TypeError::Venue);
        }
        Ok(PoolFrame {
            v: self.v,
            kind: self.kind,
            venue: self.venue,
            pos: self.pos,
            ix: self.ix,
            signature: self.signature,
            pool: self.pool,
            base_mint: self.base_mint,
            quote_mint: self.quote_mint,
            chain_time: self.chain_time,
            clock_age_slots: self.clock_age_slots,
            pre: each(self.pre, |raw| raw.read()).map_err(TypeError::Shape)?,
            trade: self.trade,
            state: each(self.state, |raw| raw.read()).map_err(TypeError::Shape)?,
            fees: each(self.fees, |raw| raw.read()).map_err(TypeError::Shape)?,
            closure_hash: self.closure_hash,
            closure: each(self.closure, |raw| raw.read()).map_err(TypeError::Shape)?,
            set: self.set,
            exact: self.exact,
            status: self.status,
            migrated_to: self.migrated_to,
            mint_created: self.mint_created,
            reason: self.reason,
        })
    }
}

impl<P: Parts> PoolFrame<P> {
    /// **The frame with its parts as text**, as a notification carries it
    /// ([`Frame::Pool`]). It is written as the typed frame is, byte for
    /// byte.
    pub fn untyped(&self) -> Result<PoolFrame<Untyped>, serde_json::Error> {
        Ok(PoolFrame {
            v: self.v,
            kind: self.kind,
            venue: self.venue.clone(),
            pos: self.pos,
            ix: self.ix,
            signature: self.signature.clone(),
            pool: self.pool.clone(),
            base_mint: self.base_mint.clone(),
            quote_mint: self.quote_mint.clone(),
            chain_time: self.chain_time,
            clock_age_slots: self.clock_age_slots,
            pre: each(self.pre.as_ref(), Raw::of)?,
            trade: self.trade.clone(),
            state: each(self.state.as_ref(), Raw::of)?,
            fees: each(self.fees.as_ref(), Raw::of)?,
            closure_hash: self.closure_hash.clone(),
            closure: each(self.closure.as_ref(), Raw::of)?,
            set: self.set.clone(),
            exact: self.exact.clone(),
            status: self.status,
            migrated_to: self.migrated_to.clone(),
            mint_created: self.mint_created,
            reason: self.reason,
        })
    }
}

/// A frame that names no pool.
///
/// | `kind` | What it carries |
/// |---|---|
/// | `gap` | `reason`, `fromSlot`, `toSlot`: frames of those slots were lost |
/// | `dead` | `slot`: the abandoned slot |
/// | `lag` | `coalesced`: how many frames were folded into the last state per pool |
/// | `hello` | `origin`: who answers the subscription |
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ControlFrame {
    #[serde(deserialize_with = "version")]
    pub v: u8,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_slot: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_slot: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coalesced: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// **One frame of a notification.**
///
/// Which of the two it is, its `kind` says ([`Kind::names_a_pool`]), and
/// nothing else: a pool frame with a field that does not read is an error,
/// never a control frame that lost its pool. It is read from JSON only.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(untagged)]
pub enum Frame {
    Pool(Box<PoolFrame>),
    Control(ControlFrame),
}

impl<'de> Deserialize<'de> for Frame {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Head {
            kind: Kind,
        }
        // The frame's own text, read twice: once for its kind, once as what
        // the kind says it is.
        let text = Box::<RawValue>::deserialize(d)?;
        let head: Head = serde_json::from_str(text.get()).map_err(D::Error::custom)?;
        if head.kind.names_a_pool() {
            serde_json::from_str(text.get())
                .map(Frame::Pool)
                .map_err(D::Error::custom)
        } else {
            serde_json::from_str(text.get())
                .map(Frame::Control)
                .map_err(D::Error::custom)
        }
    }
}

/// The frames of a notification, in `pos` order.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Frames {
    pub frames: Vec<Frame>,
}

/// A closure that cannot be hashed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClosureError {
    /// The closure lacks fields: its hash is `null`. A module answers this
    /// for a closure of its own that it cannot write whole.
    Incomplete,
    /// A key that is not base58 of 32 bytes (the field's name).
    BadKey(&'static str),
    /// The venue's number does not fit the one byte the hash gives it.
    VenueNumber,
}

/// **The canonical bytes of a closure**: what its hash is taken over. A
/// module writes its closure's fields here in a fixed order, keys as their
/// 32 raw bytes, flags and decimals as one byte each. No JSON spelling
/// enters it, so the hash is the same for every producer and in every later
/// build.
#[derive(Debug, Default)]
pub struct Canon(Vec<u8>);

impl Canon {
    pub fn new() -> Canon {
        Canon(Vec::new())
    }

    /// A key, from its base58 spelling; `field` names it in the error.
    pub fn key(&mut self, field: &'static str, key: &str) -> Result<(), ClosureError> {
        let address: Address = key.parse().map_err(|_| ClosureError::BadKey(field))?;
        self.0.extend_from_slice(address.as_ref());
        Ok(())
    }

    pub fn byte(&mut self, b: u8) {
        self.0.push(b);
    }

    /// A list of keys: how many, in one byte, then each. More than 255 is
    /// refused with the field's name: the count has no room for them.
    pub fn keys<S: AsRef<str>>(
        &mut self,
        field: &'static str,
        keys: &[S],
    ) -> Result<(), ClosureError> {
        let count = u8::try_from(keys.len()).map_err(|_| ClosureError::BadKey(field))?;
        self.byte(count);
        keys.iter()
            .try_for_each(|key| self.key(field, key.as_ref()))
    }
}

/// **`closureHash`**: the first 8 bytes of SHA-256 over the frame's
/// version, the venue's number, the pool and the closure's canonical bytes,
/// as 16 lowercase hex digits.
///
/// The venue's number ([`VenueId`](dad_venue::VenueId)) enters as one
/// byte: a number past 255 has no hash.
pub fn closure_hash(
    venue: dad_venue::VenueId,
    pool: &str,
    closure: &Canon,
) -> Result<String, ClosureError> {
    let venue = u8::try_from(venue.0).map_err(|_| ClosureError::VenueNumber)?;
    let mut head = Canon::new();
    head.byte(FRAME_VERSION);
    head.byte(venue);
    head.key("pool", pool)?;
    Ok(sha256_prefix_hex(&[&head.0, &closure.0]))
}

/// `sha256(parts)[..8]` as 16 lowercase hex digits.
pub fn sha256_prefix_hex(parts: &[&[u8]]) -> String {
    let digest = dad_wire::pda::sha256v(parts);
    let mut out = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_venue::VenueId;

    const WSOL: &str = "So11111111111111111111111111111111111111112";
    const TOKEN: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
    const TOKEN_2022: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";

    /// The parts of a bonding curve, as a module would declare them.
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Curve {}

    #[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
    #[serde(rename_all = "camelCase")]
    struct CurveState {
        virtual_token_reserves: Atoms,
        virtual_quote_reserves: Atoms,
        real_token_reserves: Atoms,
        real_quote_reserves: Atoms,
        complete: bool,
    }

    #[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
    #[serde(rename_all = "camelCase")]
    struct CurvePre {
        real_token_reserves: Atoms,
    }

    #[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
    #[serde(rename_all = "camelCase")]
    struct CurveFees {
        protocol_bps: u16,
        protocol_amount: Atoms,
        creator_bps: u16,
        creator_amount: Atoms,
        cashback_bps: u16,
    }

    #[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
    #[serde(rename_all = "camelCase")]
    struct CurveClosure {
        mint: String,
        creator: String,
    }

    impl Parts for Curve {
        const VENUE: &'static str = "PumpFunBc";
        type State = CurveState;
        type Pre = CurvePre;
        type Fees = CurveFees;
        type Closure = CurveClosure;
    }

    /// A venue with the shapes of the first under another name: only the
    /// name tells their frames apart.
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Twin {}

    impl Parts for Twin {
        const VENUE: &'static str = "Twin";
        type State = CurveState;
        type Pre = CurvePre;
        type Fees = CurveFees;
        type Closure = CurveClosure;
    }

    /// Another venue, whose frames carry a state and nothing else.
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Other {}

    impl Parts for Other {
        const VENUE: &'static str = "Other";
        type State = CurveState;
        type Pre = Never;
        type Fees = Never;
        type Closure = Never;
    }

    fn swap() -> PoolFrame<Curve> {
        PoolFrame {
            v: FRAME_VERSION,
            kind: Kind::Swap,
            venue: "PumpFunBc".into(),
            pos: Pos(449_626_238, 812, 9),
            ix: Ix(5, -1),
            signature: "sig".into(),
            pool: "curve".into(),
            base_mint: "mint".into(),
            quote_mint: WSOL.into(),
            chain_time: Some(1_790_000_000),
            clock_age_slots: Some(0),
            pre: None,
            trade: Some(Trade {
                input_mint: WSOL.into(),
                output_mint: "mint".into(),
                in_amount: Atoms(9_876),
                out_amount: Atoms(350_927_757),
                swap_mode: SwapMode::ExactIn,
            }),
            state: Some(CurveState {
                virtual_token_reserves: Atoms(1_069_495_122_987_765),
                virtual_quote_reserves: Atoms(30_098_313_969),
                real_token_reserves: Atoms(789_595_122_987_765),
                real_quote_reserves: Atoms(98_313_969),
                complete: false,
            }),
            fees: Some(CurveFees {
                protocol_bps: 95,
                protocol_amount: Atoms(94),
                creator_bps: 30,
                creator_amount: Atoms(30),
                cashback_bps: 0,
            }),
            closure_hash: None,
            closure: None,
            set: None,
            exact: Exact::Yes,
            status: None,
            migrated_to: None,
            mint_created: None,
            reason: None,
        }
    }

    /// A swap frame as it travels: the order of its fields, atoms as
    /// strings, and nothing for what is absent but the three fields that
    /// are always written (`chainTime`, `pre`, `closureHash`).
    const SWAP_ON_THE_WIRE: &str = r#"{"v":2,"kind":"swap","venue":"PumpFunBc","pos":[449626238,812,9],"ix":[5,-1],"signature":"sig","pool":"curve","baseMint":"mint","quoteMint":"So11111111111111111111111111111111111111112","chainTime":1790000000,"clockAgeSlots":0,"pre":null,"trade":{"inputMint":"So11111111111111111111111111111111111111112","outputMint":"mint","inAmount":"9876","outAmount":"350927757","swapMode":"ExactIn"},"state":{"virtualTokenReserves":"1069495122987765","virtualQuoteReserves":"30098313969","realTokenReserves":"789595122987765","realQuoteReserves":"98313969","complete":false},"fees":{"protocolBps":95,"protocolAmount":"94","creatorBps":30,"creatorAmount":"30","cashbackBps":0},"closureHash":null,"exact":true}"#;

    /// A frame with every field it can carry, each with a value of its own.
    fn full() -> PoolFrame<Curve> {
        PoolFrame {
            kind: Kind::Create,
            chain_time: None,
            clock_age_slots: Some(3),
            pre: Some(CurvePre {
                real_token_reserves: Atoms(7),
            }),
            trade: Some(Trade {
                swap_mode: SwapMode::ExactOut,
                ..swap().trade.unwrap()
            }),
            closure_hash: Some("678e4a80146e657d".into()),
            closure: Some(CurveClosure {
                mint: "m".into(),
                creator: "c".into(),
            }),
            set: Some(BTreeMap::from([("creator".into(), "c".into())])),
            exact: Exact::Not {
                missing: vec!["state.baseVault".into()],
                reason: ExactReason::IntraTx,
            },
            status: Some(PoolStatus::Migrated),
            migrated_to: Some(MigratedTo {
                venue: "Other".into(),
                pool: "p2".into(),
            }),
            mint_created: Some(true),
            reason: Some(InvalidReason::ChainBroken),
            ..swap()
        }
    }

    /// The same, as it travels: every name and the place of every field.
    const FULL_ON_THE_WIRE: &str = r#"{"v":2,"kind":"create","venue":"PumpFunBc","pos":[449626238,812,9],"ix":[5,-1],"signature":"sig","pool":"curve","baseMint":"mint","quoteMint":"So11111111111111111111111111111111111111112","chainTime":null,"clockAgeSlots":3,"pre":{"realTokenReserves":"7"},"trade":{"inputMint":"So11111111111111111111111111111111111111112","outputMint":"mint","inAmount":"9876","outAmount":"350927757","swapMode":"ExactOut"},"state":{"virtualTokenReserves":"1069495122987765","virtualQuoteReserves":"30098313969","realTokenReserves":"789595122987765","realQuoteReserves":"98313969","complete":false},"fees":{"protocolBps":95,"protocolAmount":"94","creatorBps":30,"creatorAmount":"30","cashbackBps":0},"closureHash":"678e4a80146e657d","closure":{"mint":"m","creator":"c"},"set":{"creator":"c"},"exact":{"missing":["state.baseVault"],"reason":"intra_tx"},"status":"migrated","migratedTo":{"venue":"Other","pool":"p2"},"mintCreated":true,"reason":"chain_broken"}"#;

    #[test]
    fn a_typed_frame_travels_as_the_wire_spells_it() {
        for (frame, wire) in [(swap(), SWAP_ON_THE_WIRE), (full(), FULL_ON_THE_WIRE)] {
            assert_eq!(serde_json::to_string(&frame).unwrap(), wire);
            let back: PoolFrame<Curve> = serde_json::from_str(wire).unwrap();
            assert_eq!(back, frame);
        }
    }

    /// A reader that does not know the venue keeps the parts as they came,
    /// and writes the frame back byte for byte, whatever order the venue
    /// wrote its fields in.
    #[test]
    fn an_untyped_frame_is_written_back_byte_for_byte() {
        for wire in [SWAP_ON_THE_WIRE, FULL_ON_THE_WIRE] {
            let untyped: PoolFrame = serde_json::from_str(wire).unwrap();
            assert_eq!(serde_json::to_string(&untyped).unwrap(), wire);
        }
        let untyped: PoolFrame = serde_json::from_str(FULL_ON_THE_WIRE).unwrap();
        assert_eq!(
            untyped.state.as_ref().map(Raw::text),
            Some(
                r#"{"virtualTokenReserves":"1069495122987765","virtualQuoteReserves":"30098313969","realTokenReserves":"789595122987765","realQuoteReserves":"98313969","complete":false}"#
            )
        );
        assert_eq!(
            untyped.pre.as_ref().map(Raw::text),
            Some(r#"{"realTokenReserves":"7"}"#)
        );
        // Two frames are one frame when their parts are the same text.
        let same: PoolFrame = serde_json::from_str(FULL_ON_THE_WIRE).unwrap();
        assert_eq!(untyped, same);
        let other_state = FULL_ON_THE_WIRE.replace(r#""complete":false"#, r#""complete":true"#);
        let differs: PoolFrame = serde_json::from_str(&other_state).unwrap();
        assert_ne!(untyped, differs);
        // A venue nobody knows reads too.
        let unknown = SWAP_ON_THE_WIRE.replace("PumpFunBc", "Somebody");
        let frame: PoolFrame = serde_json::from_str(&unknown).unwrap();
        assert_eq!(frame.venue, "Somebody");
        assert_eq!(serde_json::to_string(&frame).unwrap(), unknown);
    }

    /// The two ways to a typed frame give one frame, with every field: read
    /// directly, and read untyped and then typed. And back.
    #[test]
    fn an_untyped_frame_becomes_the_venues_own_and_back() {
        for (frame, wire) in [(swap(), SWAP_ON_THE_WIRE), (full(), FULL_ON_THE_WIRE)] {
            let untyped: PoolFrame = serde_json::from_str(wire).unwrap();
            let typed: PoolFrame<Curve> = untyped.clone().typed().unwrap();
            assert_eq!(typed, frame);
            assert_eq!(frame.untyped().unwrap(), untyped);
        }
    }

    #[test]
    fn a_frame_of_another_venue_or_shape_does_not_become_this_ones() {
        let untyped: PoolFrame = serde_json::from_str(FULL_ON_THE_WIRE).unwrap();
        // Another venue's module does not take it, either way in.
        assert!(matches!(
            untyped.clone().typed::<Other>(),
            Err(TypeError::Venue)
        ));
        assert!(serde_json::from_str::<PoolFrame<Other>>(FULL_ON_THE_WIRE).is_err());
        // Not even one whose parts have the very same shapes: the name of
        // the venue is checked, by both readers.
        assert!(matches!(untyped.typed::<Twin>(), Err(TypeError::Venue)));
        assert!(serde_json::from_str::<PoolFrame<Twin>>(FULL_ON_THE_WIRE).is_err());
        let twin = FULL_ON_THE_WIRE.replace(r#""venue":"PumpFunBc""#, r#""venue":"Twin""#);
        assert!(serde_json::from_str::<PoolFrame<Twin>>(&twin).is_ok());
        assert!(serde_json::from_str::<PoolFrame<Curve>>(&twin).is_err());
        // Each part is read, and one of another shape is an error, not a
        // default: here each in turn is a number where an object belongs.
        for part in ["pre", "state", "fees", "closure"] {
            let mut value: serde_json::Value = serde_json::from_str(FULL_ON_THE_WIRE).unwrap();
            value[part] = serde_json::json!(7);
            let text = value.to_string();
            let odd: PoolFrame = serde_json::from_str(&text).unwrap();
            assert!(
                matches!(odd.typed::<Curve>(), Err(TypeError::Shape(_))),
                "{part}"
            );
            assert!(
                serde_json::from_str::<PoolFrame<Curve>>(&text).is_err(),
                "{part}"
            );
        }
        // An amount written as a number is not an amount.
        let number = SWAP_ON_THE_WIRE.replace(
            r#""realQuoteReserves":"98313969""#,
            r#""realQuoteReserves":98313969"#,
        );
        let frame: PoolFrame = serde_json::from_str(&number).unwrap();
        assert!(matches!(frame.typed::<Curve>(), Err(TypeError::Shape(_))));
        // A key written twice is refused by both readers alike.
        let twice =
            SWAP_ON_THE_WIRE.replace(r#""complete":false"#, r#""complete":true,"complete":false"#);
        let frame: PoolFrame = serde_json::from_str(&twice).unwrap();
        assert!(matches!(frame.typed::<Curve>(), Err(TypeError::Shape(_))));
        assert!(serde_json::from_str::<PoolFrame<Curve>>(&twice).is_err());
        // A venue that carries no fees does not read a frame that has them.
        let other = SWAP_ON_THE_WIRE.replace("PumpFunBc", "Other");
        let frame: PoolFrame = serde_json::from_str(&other).unwrap();
        assert!(matches!(frame.typed::<Other>(), Err(TypeError::Shape(_))));
    }

    /// A field this reader does not know is ignored, in the envelope and in
    /// a part; a frame of another version is not read at all.
    #[test]
    fn an_unknown_field_is_ignored_and_another_version_is_refused() {
        let more = SWAP_ON_THE_WIRE
            .replace(r#""exact":true"#, r#""exact":true,"later":{"a":1}"#)
            .replace(r#""complete":false"#, r#""complete":false,"later":"x""#);
        let typed: PoolFrame<Curve> = serde_json::from_str(&more).unwrap();
        assert_eq!(typed, swap());
        let untyped: PoolFrame = serde_json::from_str(&more).unwrap();
        assert_eq!(untyped.typed::<Curve>().unwrap(), swap());

        for other in [1, 3] {
            let wire = SWAP_ON_THE_WIRE.replace(r#""v":2"#, &format!(r#""v":{other}"#));
            assert!(
                serde_json::from_str::<PoolFrame>(&wire).is_err(),
                "v{other}"
            );
            assert!(serde_json::from_str::<PoolFrame<Curve>>(&wire).is_err());
            assert!(serde_json::from_str::<Frame>(&wire).is_err());
        }
        assert!(serde_json::from_str::<ControlFrame>(r#"{"v":3,"kind":"gap"}"#).is_err());
        assert!(serde_json::from_str::<Frame>(r#"{"v":3,"kind":"gap"}"#).is_err());
    }

    /// Every word the wire spells, each once: a name changed here is a
    /// reader somewhere that stops reading.
    #[test]
    fn the_words_of_the_wire_are_pinned() {
        fn word<T: Serialize>(x: T) -> String {
            serde_json::to_string(&x).unwrap()
        }
        let kinds = [
            (Kind::Swap, "swap", true),
            (Kind::Liquidity, "liquidity", true),
            (Kind::Create, "create", true),
            (Kind::Status, "status", true),
            (Kind::Config, "config", true),
            (Kind::Invalidate, "invalidate", true),
            (Kind::Gap, "gap", false),
            (Kind::Dead, "dead", false),
            (Kind::Lag, "lag", false),
            (Kind::Hello, "hello", false),
        ];
        for (kind, spelled, pool) in kinds {
            assert_eq!(word(kind), format!("\"{spelled}\""));
            assert_eq!(kind.names_a_pool(), pool, "{spelled}");
            assert_eq!(serde_json::from_str::<Kind>(&word(kind)).unwrap(), kind);
        }
        assert_eq!(word(SwapMode::ExactIn), r#""ExactIn""#);
        assert_eq!(word(SwapMode::ExactOut), r#""ExactOut""#);
        assert_eq!(word(ExactReason::Chain), r#""chain""#);
        assert_eq!(word(ExactReason::FeeTier), r#""fee_tier""#);
        assert_eq!(word(ExactReason::IntraTx), r#""intra_tx""#);
        for (status, spelled) in [
            (PoolStatus::Active, "active"),
            (PoolStatus::Disabled, "disabled"),
            (PoolStatus::Complete, "complete"),
            (PoolStatus::Migrated, "migrated"),
        ] {
            assert_eq!(word(status), format!("\"{spelled}\""));
        }
        for (reason, spelled) in [
            (InvalidReason::LogTruncated, "log_truncated"),
            (InvalidReason::InconsistentLog, "inconsistent_log"),
            (InvalidReason::InconsistentBalances, "inconsistent_balances"),
            (InvalidReason::UnknownLayout, "unknown_layout"),
            (InvalidReason::UnknownConfig, "unknown_config"),
            (InvalidReason::MissingConfig, "missing_config"),
            (InvalidReason::ChainBroken, "chain_broken"),
        ] {
            assert_eq!(word(reason), format!("\"{spelled}\""));
        }
        assert_eq!(word(Pos(10, 5, 63)), "[10,5,63]");
        assert_eq!(word(Ix(5, -1)), "[5,-1]");
    }

    #[test]
    fn exact_is_true_or_names_what_is_missing() {
        assert_eq!(serde_json::to_string(&Exact::Yes).unwrap(), "true");
        let not = Exact::Not {
            missing: vec!["state.baseVault".into()],
            reason: ExactReason::IntraTx,
        };
        let s = serde_json::to_string(&not).unwrap();
        assert_eq!(s, r#"{"missing":["state.baseVault"],"reason":"intra_tx"}"#);
        assert_eq!(serde_json::from_str::<Exact>(&s).unwrap(), not);
        assert_eq!(serde_json::from_str::<Exact>("true").unwrap(), Exact::Yes);
        assert!(serde_json::from_str::<Exact>("false").is_err());
    }

    #[test]
    fn packed_pos_orders_like_pos_and_refuses_what_does_not_fit() {
        let a = Pos(10, 5, 63);
        let b = Pos(10, 6, 0);
        let c = Pos(11, 0, 0);
        assert!(a < b && b < c);
        assert!(a.packed() < b.packed() && b.packed() < c.packed());
        assert_eq!(Pos(1, 1, 1).packed(), Some((1 << 32) | (1 << 12) | 1));
        // On the border of each field: the last value that fits, and the
        // first that does not.
        assert_eq!(
            Pos((1 << 32) - 1, (1 << 20) - 1, (1 << 12) - 1).packed(),
            Some(u64::MAX)
        );
        assert_eq!(Pos(1 << 32, 0, 0).packed(), None);
        assert_eq!(Pos(1, 1 << 20, 0).packed(), None);
        assert_eq!(Pos(1, 0, 1 << 12).packed(), None);
    }

    /// A control frame with every field, as it travels, and the two kinds of
    /// frame told apart by their kind in one notification.
    #[test]
    fn a_notification_carries_both_kinds_of_frame() {
        let control = ControlFrame {
            v: FRAME_VERSION,
            kind: Kind::Gap,
            reason: Some("ingest_reconnect".into()),
            from_slot: Some(1),
            to_slot: Some(2),
            slot: Some(3),
            coalesced: Some(4),
            origin: Some("a".into()),
        };
        let control_wire = r#"{"v":2,"kind":"gap","reason":"ingest_reconnect","fromSlot":1,"toSlot":2,"slot":3,"coalesced":4,"origin":"a"}"#;
        assert_eq!(serde_json::to_string(&control).unwrap(), control_wire);
        let bare = ControlFrame {
            reason: None,
            from_slot: None,
            to_slot: None,
            slot: None,
            coalesced: None,
            origin: None,
            kind: Kind::Hello,
            ..control
        };
        assert_eq!(
            serde_json::to_string(&bare).unwrap(),
            r#"{"v":2,"kind":"hello"}"#
        );

        let frames = Frames {
            frames: vec![
                Frame::Pool(Box::new(full().untyped().unwrap())),
                Frame::Control(control),
                Frame::Pool(Box::new(swap().untyped().unwrap())),
            ],
        };
        let wire =
            format!(r#"{{"frames":[{FULL_ON_THE_WIRE},{control_wire},{SWAP_ON_THE_WIRE}]}}"#);
        assert_eq!(serde_json::to_string(&frames).unwrap(), wire);
        assert_eq!(serde_json::from_str::<Frames>(&wire).unwrap(), frames);
    }

    /// **A pool frame that does not read is an error, never a control frame
    /// that lost its pool.** Each of these is a pool frame with one thing a
    /// reader cannot take: read as a control frame, an `invalidate` would be
    /// dropped and its pool quoted on.
    #[test]
    fn a_pool_frame_that_does_not_read_is_not_a_control_frame() {
        let invalidate = r#"{"v":2,"kind":"invalidate","venue":"PumpFunBc","pos":[1,2,3],"ix":[0,-1],"signature":"s","pool":"p","chainTime":null,"pre":null,"closureHash":null,"exact":true,"reason":"chain_broken"}"#;
        let Frame::Pool(read) = serde_json::from_str::<Frame>(invalidate).unwrap() else {
            panic!("an invalidate is a pool frame")
        };
        assert_eq!(
            (read.pool.as_str(), read.reason),
            ("p", Some(InvalidReason::ChainBroken))
        );
        for broken in [
            invalidate.replace("chain_broken", "a_reason_from_the_future"),
            invalidate.replace(r#""exact":true"#, r#""exact":false"#),
            invalidate.replace("[1,2,3]", "[1,2,70000]"),
            invalidate.replace(r#""pool":"p","#, ""),
            r#"{"v":2,"kind":"swap"}"#.to_string(),
        ] {
            assert!(serde_json::from_str::<Frame>(&broken).is_err(), "{broken}");
        }
        // A control frame is one whatever else it carries, and a frame with
        // no kind, or a kind nobody knows, is no frame.
        let gap = r#"{"v":2,"kind":"gap","venue":"PumpFunBc","pool":"p","fromSlot":1}"#;
        assert!(matches!(
            serde_json::from_str::<Frame>(gap),
            Ok(Frame::Control(ControlFrame {
                from_slot: Some(1),
                ..
            }))
        ));
        assert!(serde_json::from_str::<Frame>(r#"{"v":2}"#).is_err());
        assert!(serde_json::from_str::<Frame>(r#"{"v":2,"kind":"later"}"#).is_err());
    }

    /// A pool `config` the producer could not complete names the pool, the
    /// mint its instruction names and `set`, and no quote mint.
    #[test]
    fn a_config_without_closure_names_its_change() {
        let mut f = swap();
        f.kind = Kind::Config;
        (f.trade, f.state, f.fees) = (None, None, None);
        f.quote_mint = String::new();
        f.set = Some(BTreeMap::from([("creator".into(), "new".into())]));
        let wire = r#"{"v":2,"kind":"config","venue":"PumpFunBc","pos":[449626238,812,9],"ix":[5,-1],"signature":"sig","pool":"curve","baseMint":"mint","chainTime":1790000000,"clockAgeSlots":0,"pre":null,"closureHash":null,"set":{"creator":"new"},"exact":true}"#;
        assert_eq!(serde_json::to_string(&f).unwrap(), wire);
        let Frame::Pool(pool) = serde_json::from_str::<Frame>(wire).unwrap() else {
            panic!("read as a control frame")
        };
        assert_eq!(pool.typed::<Curve>().unwrap(), f);
    }

    #[test]
    fn the_hash_prefix_is_sha_256s() {
        // The first eight bytes of SHA-256("abc"), from the standard.
        assert_eq!(sha256_prefix_hex(&[b"abc"]), "ba7816bf8f01cfea");
        // The parts are hashed as one run of bytes.
        assert_eq!(sha256_prefix_hex(&[b"a", b"bc"]), "ba7816bf8f01cfea");
        assert_eq!(sha256_prefix_hex(&[b"", b"abc", b""]), "ba7816bf8f01cfea");
        // SHA-256 of nothing starts e3 b0 c4 42 98 fc 1c 14.
        assert_eq!(sha256_prefix_hex(&[]), "e3b0c44298fc1c14");
        // A byte below 16 keeps its leading zero: SHA-256("a") starts
        // ca 97 81 12 ca 1b bd ca, and of "b" 3e 23 e8 16 00 39 59 4a.
        assert_eq!(sha256_prefix_hex(&[b"b"]), "3e23e8160039594a");
    }

    /// **The encoding is pinned.** Three closures written field by field,
    /// as a module writes its own, and the hashes this encoding gives them:
    /// a producer and a reader of any build agree on them, and they move
    /// only with a new `v`.
    #[test]
    fn a_closure_hashes_the_same_in_every_build() {
        let (a, b, c) = (WSOL, TOKEN, TOKEN_2022);
        let mut curve = Canon::new();
        for (field, key) in [
            ("mint", c),
            ("quoteMint", a),
            ("baseTokenProgram", c),
            ("quoteTokenProgram", b),
            ("creator", b),
        ] {
            curve.key(field, key).unwrap();
        }
        for byte in [0, 0, 6, 9] {
            curve.byte(byte);
        }
        assert_eq!(
            closure_hash(VenueId(0), a, &curve).as_deref(),
            Ok("678e4a80146e657d")
        );
        // The venue and the pool enter the hash.
        assert_ne!(
            closure_hash(VenueId(1), a, &curve),
            closure_hash(VenueId(0), a, &curve)
        );
        assert_ne!(
            closure_hash(VenueId(0), b, &curve),
            closure_hash(VenueId(0), a, &curve)
        );

        let virtual_pool = |hook: Option<&[&str]>| {
            let mut w = Canon::new();
            for (field, key) in [
                ("config", b),
                ("baseMint", c),
                ("quoteMint", a),
                ("baseVault", b),
                ("quoteVault", b),
                ("baseTokenProgram", c),
                ("quoteTokenProgram", b),
            ] {
                w.key(field, key).unwrap();
            }
            w.byte(6);
            w.byte(9);
            if let Some(accounts) = hook {
                w.keys("transferHookAccounts", accounts).unwrap();
            }
            closure_hash(VenueId(9), a, &w)
        };
        assert_eq!(virtual_pool(None).as_deref(), Ok("9da858bb3471cb2a"));
        assert_eq!(
            virtual_pool(Some(&[a, c])).as_deref(),
            Ok("799255c4d0743a3c")
        );
    }

    /// A list of keys is its count and its keys: an empty list is not no
    /// list, the order counts, and a list the count has no room for is
    /// refused.
    #[test]
    fn a_list_of_keys_is_counted() {
        let hash = |build: &dyn Fn(&mut Canon)| {
            let mut w = Canon::new();
            build(&mut w);
            closure_hash(VenueId(0), WSOL, &w).unwrap()
        };
        let none = hash(&|_| {});
        let empty = hash(&|w| w.keys::<&str>("k", &[]).unwrap());
        let one = hash(&|w| w.keys("k", &[TOKEN]).unwrap());
        let two = hash(&|w| w.keys("k", &[TOKEN, TOKEN_2022]).unwrap());
        let swapped = hash(&|w| w.keys("k", &[TOKEN_2022, TOKEN]).unwrap());
        let all = [&none, &empty, &one, &two, &swapped];
        for (i, x) in all.iter().enumerate() {
            for y in all.iter().skip(i + 1) {
                assert_ne!(x, y);
            }
        }
        // The count is the one byte it says it is.
        assert_eq!(empty, hash(&|w| w.byte(0)));
        assert_eq!(
            one,
            hash(&|w| {
                w.byte(1);
                w.key("k", TOKEN).unwrap();
            })
        );
        let mut w = Canon::new();
        assert!(w.keys("k", &vec![TOKEN; 255]).is_ok());
        assert_eq!(
            w.keys("k", &vec![TOKEN; 256]),
            Err(ClosureError::BadKey("k"))
        );
        assert_eq!(
            w.keys("k", &[TOKEN, "not a key"]),
            Err(ClosureError::BadKey("k"))
        );
    }

    #[test]
    fn what_cannot_be_hashed_says_why() {
        let mut w = Canon::new();
        for not_a_key in ["not a key", "", " ", &WSOL[..WSOL.len() - 1]] {
            assert_eq!(
                w.key("creator", not_a_key),
                Err(ClosureError::BadKey("creator")),
                "{not_a_key:?}"
            );
        }
        // Nothing was written for a key that did not read.
        assert_eq!(
            closure_hash(VenueId(0), WSOL, &w),
            closure_hash(VenueId(0), WSOL, &Canon::new())
        );
        assert_eq!(
            closure_hash(VenueId(0), "pool", &w),
            Err(ClosureError::BadKey("pool"))
        );
        // The last number that fits the byte, and the first that does not.
        assert!(closure_hash(VenueId(255), WSOL, &w).is_ok());
        assert_eq!(
            closure_hash(VenueId(256), WSOL, &w),
            Err(ClosureError::VenueNumber)
        );
    }
}

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
