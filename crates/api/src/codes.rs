//! **Every code an answer can carry**, with its status and its words.
//!
//! An answer that is not a quote or a build is an error body:
//! `{error, reason, quoteId}`, with `code` after them on a decline. Two
//! bodies differ: a router that is not ready answers `{error, reasons,
//! quoteId}` with `codes` after them, and a pair whose pools hold only
//! dust answers `{error, reason, liquidity, quoteId}` with the number.
//! Clients branch on the status, on `error`, and on `reason`: each keeps
//! the status, the word or the sentence it has always had, and every
//! answer the router has sent has its row here, also those this router's
//! search no longer gives (`approx`, `unservable`, `incoherent`,
//! `dark_trader`; each says why). What is new is said in `code`, one word
//! a cause, beside today's reason and never instead of it.
//!
//! [`Code`] is that list, each with its [`Row`]: status, `error`, what
//! `reason` is ([`Reason`]: a fixed word, a sentence the [dialect]
//! writes, or the flag a client did not acknowledge), the `code` word, and
//! how the body is written ([`Body`]). Metric labels and log events take
//! the same words. [`Warning`] is the list of what `/ready` says without
//! turning red.
//!
//! The search and the assembler answer in their own words
//! ([`NoAnswer::label`], [`Declined::label`]); those are counts of theirs,
//! not the wire's. [`Code::of_answer`] and [`Code::of_declined`] map each
//! of their answers to the wire's code, one arm each, with no wildcard.
//!
//! [dialect]: crate::dialect

use dad_assembler::Declined;
use dad_search::guard;
use dad_search::route::{NoAnswer, Unpriced};
use dad_venue::{Decline, Refusal};

/// What an answer's `reason` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    /// A fixed word, the one clients already match (`no_route`, `stale`).
    Word(&'static str),
    /// A sentence, which the dialect writes from the code and a detail.
    Sentence,
    /// The word of the flag the request did not acknowledge, one of
    /// [`Flags::LABELS`](dad_search::route::Flags::LABELS).
    Flag,
    /// Nothing is written: the answer has no body.
    Nothing,
}

/// How an answer's body is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Body {
    /// `{error, reason, quoteId}`, and `code` where the error is
    /// `declined` ([`ErrorBody`](crate::shapes::ErrorBody)).
    Envelope,
    /// `{error, reasons, quoteId, codes}`: one sentence and one code a
    /// red ([`NotReadyBody`](crate::shapes::NotReadyBody)).
    NotReady,
    /// `{error, reason, liquidity, quoteId, code}`, the number in
    /// `liquidity` ([`LowLiquidityBody`](crate::shapes::LowLiquidityBody)).
    LowLiquidity,
    /// Plain text: the sentence alone.
    Text,
    /// No body.
    Empty,
}

/// What a code is about, beside itself: a code that names a part of the
/// memory or a venue is written `code:<name>` (`cannot_admit:store`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum About {
    Nothing,
    /// A part of the ledger of bytes, by its name.
    Part,
    /// A venue, by its identifier ([`Info::name`](dad_venue::Info::name)).
    Venue,
}

/// **A code's words and status.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Row {
    pub status: u16,
    /// The `error` word. Where the body is text or nothing, the word a log
    /// line says it with.
    pub error: &'static str,
    pub reason: Reason,
    /// The code's own word: the `code` of a decline, a not-ready answer's
    /// `codes`, a metric's label and a log's event. One a code, but for
    /// `nothing_to_sell`, which is said under the reason of whether the
    /// pair has a pool (`no_route` or `no_depth`).
    pub code: &'static str,
    pub body: Body,
}

/// **Every code an answer can carry.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Code {
    // 400: the request is wrong, and asking again will not change that.
    BadRequest,
    QuoteMismatch,
    InvalidRouteTicket,
    RouteTicketMismatch,
    BadRecipient,
    ZeroAmount,
    PlatformFee,
    BadAddress,
    NoInstructions,
    BadData,
    MissingBudget,
    InvalidMessage,
    // 404: there is nothing to answer with.
    NoPool,
    NothingToSellNoPool,
    NoCycle,
    NotFound,
    // 405.
    MethodNotAllowed,
    // 409: what the plan pinned has moved; a new quote may pass.
    RouteExpired,
    VenueRed,
    VenueUnverified,
    TokenProgramUnverified,
    PoolMissing,
    /// A venue that does not serve the request's wallet at what it quotes
    /// ([`Decline::Trader`]): the answer names the venue in `venue`, so that
    /// the client can quote again without it (`excludeDex`).
    VenueUnavailable,
    Satellite,
    Layout,
    TokenProgram,
    SharedAccount,
    // 413.
    BodyTooLarge,
    TxWireLimit,
    // 422: declined for this pair, this amount or this route.
    Fetching,
    Discovering,
    RereadGate,
    RereadLimit,
    NotHeld,
    Absent,
    NoDepth,
    NothingToSell,
    Inactive,
    Unsupported,
    Degenerate,
    /// A venue priced by an approximation, which is not served. This
    /// router's modules price exactly, and nothing maps here: the word is
    /// kept for a build whose venue is priced so.
    Approx,
    /// A venue priced by a model of another's answers that does not match
    /// them closely enough. No module here is priced so, and nothing maps
    /// here: the word is kept for a build whose venue is.
    Unservable,
    /// A route whose amounts do not chain. A search here builds its routes
    /// from its own steps and nothing maps here: the word is kept for a
    /// build that takes routes it did not search.
    Incoherent,
    Unbuildable,
    FilteredOut,
    TransferGuard,
    LowLiquidity,
    ExactOutShape,
    WireLimit,
    Wire,
    Recipient,
    ProgramHopLimit,
    ComputeBudget,
    /// A route through a venue the deploy's config has no live row for. Its
    /// reason is the sentence the program's gate has always answered it
    /// with, the venue's label then `has no live row in the swap on-chain
    /// config`. A build that met the same refusal after the gate, for a
    /// config that changed between the two, answered the bare word
    /// `venue_not_allowed`; this code answers the sentence for both.
    VenueNotAllowed,
    /// A venue that prices the signing wallet with a fee its quote did not
    /// see. Nothing maps here: a module says it with [`Decline::Trader`],
    /// answered [`Code::VenueUnavailable`], and the word is kept for the
    /// clients that match it.
    DarkTrader,
    FeeOverLimit,
    ImpactOverLimit,
    ImpactUnknown,
    Migrating,
    WorkSpent,
    NotAcknowledged,
    // 503: the router is not ready, each red its own code.
    StoreCold,
    FeedSilent,
    FeedRefused,
    ClockMissing,
    RentUnreadable,
    SwapConfigUnusable,
    /// The deploy's config is paused. Said `swap is paused on chain`.
    SwapPaused,
    SwapProgramUnverified,
    /// At the start, the programs the venues run are not all read yet.
    /// Said `programs_unread`.
    ProgramsUnread,
    RereadStalled,
    /// What the store held at the start (a snapshot's records) is not
    /// read again yet: the repair of the first hole is not done.
    StoreUnread,
    /// At the start of a light profile, the pools of the chosen coins are
    /// not all read yet. Said `chosen_unread`.
    ChosenUnread,
    /// A pool of the pair is to be read again and the calls the node is
    /// asked a second are spent.
    RereadBusy,
    /// A pool of the pair is to be read again and the node did not answer
    /// in time.
    RereadUnanswered,
    /// The feed is quiet and the store more than a few slots behind the
    /// node's slot, or neither states one: no quote on frozen prices.
    StoreBehind,
    MemoryCapTooSmall,
    CannotAdmit,
    Overloaded,
    RequestDeadline,
    LogBehind,
    BlockhashUnavailable,
    /// Every flight of the cold path is taken. Said `miss gate busy`, as it
    /// has always been.
    ColdPathBusy,
    /// The cold path's time for this request is spent. Said `miss budget`.
    ColdPathBudget,
    /// The directory of pools could not be read in time. Said `directory
    /// busy`; a build whose clients match older words writes them in its
    /// dialect.
    DirectoryBusy,
    // 503, another body.
    StreamCapacity,
    Rpc,
    /// A build's read of the accounts its legs need failed: retrying may
    /// pass. Its reason is the sentence of what is missing.
    ReadFailed,
    /// An account of the trader's a venue of the route must know, to say
    /// whether it serves the wallet, was not read
    /// ([`dad_venue::Pool::trader_needs`]): not the venue's refusal
    /// ([`Code::VenueUnavailable`]), and asking again may pass. The answer
    /// names the venue in `venue`, never the account.
    TraderUnread,
    RouterConfig,
    // 500.
    Internal,
}

const fn row(
    status: u16,
    error: &'static str,
    reason: Reason,
    code: &'static str,
    body: Body,
) -> Row {
    Row {
        status,
        error,
        reason,
        code,
        body,
    }
}

/// A decline: 'declined', today's reason word, and the code.
const fn declined(status: u16, reason: &'static str, code: &'static str) -> Row {
    row(
        status,
        "declined",
        Reason::Word(reason),
        code,
        Body::Envelope,
    )
}

/// An error whose reason is a sentence, and whose code is its error word.
const fn said(status: u16, error: &'static str) -> Row {
    row(status, error, Reason::Sentence, error, Body::Envelope)
}

/// A red of readiness: 503 `not_ready`, its sentence in `reasons`.
const fn red(code: &'static str) -> Row {
    row(503, "not_ready", Reason::Sentence, code, Body::NotReady)
}

impl Code {
    /// Every code, in the order of the variants.
    pub const ALL: [Code; 91] = [
        Code::BadRequest,
        Code::QuoteMismatch,
        Code::InvalidRouteTicket,
        Code::RouteTicketMismatch,
        Code::BadRecipient,
        Code::ZeroAmount,
        Code::PlatformFee,
        Code::BadAddress,
        Code::NoInstructions,
        Code::BadData,
        Code::MissingBudget,
        Code::InvalidMessage,
        Code::NoPool,
        Code::NothingToSellNoPool,
        Code::NoCycle,
        Code::NotFound,
        Code::MethodNotAllowed,
        Code::RouteExpired,
        Code::VenueRed,
        Code::VenueUnverified,
        Code::PoolMissing,
        Code::Satellite,
        Code::Layout,
        Code::TokenProgram,
        Code::SharedAccount,
        Code::BodyTooLarge,
        Code::TxWireLimit,
        Code::Fetching,
        Code::Discovering,
        Code::RereadGate,
        Code::NotHeld,
        Code::Absent,
        Code::NoDepth,
        Code::NothingToSell,
        Code::Inactive,
        Code::Unsupported,
        Code::Degenerate,
        Code::Approx,
        Code::Unservable,
        Code::Incoherent,
        Code::Unbuildable,
        Code::FilteredOut,
        Code::TransferGuard,
        Code::LowLiquidity,
        Code::ExactOutShape,
        Code::WireLimit,
        Code::Wire,
        Code::Recipient,
        Code::ProgramHopLimit,
        Code::ComputeBudget,
        Code::VenueNotAllowed,
        Code::DarkTrader,
        Code::FeeOverLimit,
        Code::ImpactOverLimit,
        Code::ImpactUnknown,
        Code::Migrating,
        Code::WorkSpent,
        Code::NotAcknowledged,
        Code::StoreCold,
        Code::FeedSilent,
        Code::FeedRefused,
        Code::ClockMissing,
        Code::RentUnreadable,
        Code::SwapConfigUnusable,
        Code::SwapPaused,
        Code::SwapProgramUnverified,
        Code::ProgramsUnread,
        Code::RereadStalled,
        Code::MemoryCapTooSmall,
        Code::CannotAdmit,
        Code::Overloaded,
        Code::RequestDeadline,
        Code::LogBehind,
        Code::BlockhashUnavailable,
        Code::ColdPathBusy,
        Code::ColdPathBudget,
        Code::DirectoryBusy,
        Code::StreamCapacity,
        Code::Rpc,
        Code::ReadFailed,
        Code::RouterConfig,
        Code::Internal,
        Code::RereadLimit,
        Code::TokenProgramUnverified,
        Code::StoreUnread,
        Code::StoreBehind,
        Code::ChosenUnread,
        Code::RereadBusy,
        Code::RereadUnanswered,
        Code::VenueUnavailable,
        Code::TraderUnread,
    ];

    /// **The code's words and status.** The match has no wildcard: a code
    /// without its row does not compile.
    pub const fn row(self) -> Row {
        match self {
            Code::BadRequest => said(400, "bad_request"),
            Code::QuoteMismatch => said(400, "quote_mismatch"),
            Code::InvalidRouteTicket => said(400, "invalid_route_ticket"),
            Code::RouteTicketMismatch => said(400, "route_ticket_mismatch"),
            Code::BadRecipient => said(400, "bad_recipient"),
            Code::ZeroAmount => declined(400, "zero_amount", "zero_amount"),
            Code::PlatformFee => declined(400, "platform_fee", "platform_fee"),
            Code::BadAddress => said(400, "bad_address"),
            Code::NoInstructions => said(400, "no_instructions"),
            Code::BadData => said(400, "bad_data"),
            Code::MissingBudget => said(400, "missing_budget"),
            Code::InvalidMessage => said(400, "invalid_message"),
            Code::NoPool => declined(404, "no_route", "no_pool"),
            Code::NothingToSellNoPool => declined(404, "no_route", "nothing_to_sell"),
            Code::NoCycle => declined(404, "no_cycle", "no_cycle"),
            Code::NotFound => row(
                404,
                "not_found",
                Reason::Word("no such route"),
                "not_found",
                Body::Envelope,
            ),
            Code::MethodNotAllowed => row(
                405,
                "method_not_allowed",
                Reason::Nothing,
                "method_not_allowed",
                Body::Empty,
            ),
            Code::RouteExpired => row(
                409,
                "route_expired",
                Reason::Word("Expired"),
                "route_expired",
                Body::Envelope,
            ),
            Code::VenueRed => said(409, "venue_red"),
            Code::VenueUnverified => said(409, "venue_unverified"),
            Code::TokenProgramUnverified => said(409, "token_program_unverified"),
            Code::PoolMissing => declined(409, "pool_missing", "pool_missing"),
            Code::VenueUnavailable => declined(409, "venue_unavailable", "venue_unavailable"),
            Code::Satellite => declined(409, "satellite", "satellite"),
            Code::Layout => declined(409, "layout", "layout"),
            Code::TokenProgram => declined(409, "token_program", "token_program"),
            Code::SharedAccount => declined(409, "shared_account", "shared_account"),
            Code::BodyTooLarge => row(
                413,
                "body_too_large",
                Reason::Sentence,
                "body_too_large",
                Body::Text,
            ),
            Code::TxWireLimit => row(
                413,
                "wire_limit",
                Reason::Sentence,
                "message_too_large",
                Body::Envelope,
            ),
            Code::Fetching => declined(422, "cold_unresolved", "fetching"),
            Code::Discovering => declined(422, "cold_unresolved", "discovering"),
            Code::RereadGate => declined(422, "stale", "reread_gate"),
            Code::RereadLimit => declined(422, "stale", "reread_limit"),
            Code::RereadBusy => declined(422, "stale", "reread_busy"),
            Code::RereadUnanswered => declined(422, "stale", "reread_unanswered"),
            Code::NotHeld => declined(422, "missing_account", "not_held"),
            Code::Absent => declined(422, "missing_account", "absent"),
            Code::NoDepth => declined(422, "no_depth", "no_depth"),
            Code::NothingToSell => declined(422, "no_depth", "nothing_to_sell"),
            Code::Inactive => declined(422, "inactive", "inactive"),
            Code::Unsupported => declined(422, "unsupported", "unsupported"),
            Code::Degenerate => declined(422, "degenerate", "degenerate"),
            Code::Approx => declined(422, "approx", "approx"),
            Code::Unservable => declined(422, "unservable", "unservable"),
            Code::Incoherent => declined(422, "incoherent", "incoherent"),
            Code::Unbuildable => declined(422, "unbuildable", "unbuildable"),
            Code::FilteredOut => declined(422, "filtered_out", "filtered_out"),
            Code::TransferGuard => declined(422, "transfer_guard", "transfer_guard"),
            Code::LowLiquidity => row(
                422,
                "declined",
                Reason::Word("low_liquidity"),
                "low_liquidity",
                Body::LowLiquidity,
            ),
            Code::ExactOutShape => declined(422, "exact_out_shape", "exact_out_shape"),
            Code::WireLimit => declined(422, "wire_limit", "wire_limit"),
            Code::Wire => declined(422, "wire", "wire"),
            Code::Recipient => declined(422, "wire", "recipient"),
            Code::ProgramHopLimit => declined(422, "program_hop_limit", "program_hop_limit"),
            Code::ComputeBudget => declined(422, "compute_budget", "compute_budget"),
            Code::VenueNotAllowed => row(
                422,
                "declined",
                Reason::Sentence,
                "venue_not_allowed",
                Body::Envelope,
            ),
            Code::DarkTrader => declined(422, "dark_trader", "dark_trader"),
            Code::FeeOverLimit => declined(422, "fee_over_limit", "fee_over_limit"),
            Code::ImpactOverLimit => declined(422, "impact_over_limit", "impact_over_limit"),
            Code::ImpactUnknown => declined(422, "impact_unknown", "impact_unknown"),
            Code::Migrating => declined(422, "migrating", "migrating"),
            Code::WorkSpent => declined(422, "work_spent", "work_spent"),
            Code::NotAcknowledged => row(
                422,
                "declined",
                Reason::Flag,
                "not_acknowledged",
                Body::Envelope,
            ),
            Code::StoreCold => red("store_cold"),
            Code::FeedSilent => red("feed_silent"),
            Code::FeedRefused => red("feed_refused"),
            Code::ClockMissing => red("clock_missing"),
            Code::RentUnreadable => red("rent_unreadable"),
            Code::SwapConfigUnusable => red("swap_config_unusable"),
            Code::SwapPaused => red("swap_paused"),
            Code::SwapProgramUnverified => red("swap_program_unverified"),
            Code::ProgramsUnread => red("programs_unread"),
            Code::RereadStalled => red("reread_stalled"),
            Code::StoreUnread => red("store_unread"),
            Code::ChosenUnread => red("chosen_unread"),
            Code::StoreBehind => red("store_behind"),
            Code::MemoryCapTooSmall => red("memory_cap_too_small"),
            Code::CannotAdmit => red("cannot_admit"),
            Code::Overloaded => red("overloaded"),
            Code::RequestDeadline => red("request_deadline"),
            Code::LogBehind => red("log_behind"),
            Code::BlockhashUnavailable => red("blockhash_unavailable"),
            Code::ColdPathBusy => red("cold_path_busy"),
            Code::ColdPathBudget => red("cold_path_budget"),
            Code::DirectoryBusy => red("directory_busy"),
            Code::StreamCapacity => said(503, "stream_capacity"),
            Code::Rpc => said(503, "rpc"),
            Code::ReadFailed => row(
                503,
                "declined",
                Reason::Sentence,
                "read_failed",
                Body::Envelope,
            ),
            Code::TraderUnread => declined(503, "trader_unread", "trader_unread"),
            Code::RouterConfig => declined(503, "router_config", "router_config"),
            Code::Internal => said(500, "internal"),
        }
    }

    pub const fn status(self) -> u16 {
        self.row().status
    }

    pub const fn error(self) -> &'static str {
        self.row().error
    }

    pub const fn reason(self) -> Reason {
        self.row().reason
    }

    pub const fn code(self) -> &'static str {
        self.row().code
    }

    pub const fn body(self) -> Body {
        self.row().body
    }

    /// Whether the body carries `code`: a decline does; a not-ready
    /// answer carries it in `codes`; other bodies say it in `error`.
    pub fn writes_code(self) -> bool {
        self.error() == "declined"
    }

    /// What the code names beside itself.
    pub const fn about(self) -> About {
        match self {
            Code::CannotAdmit => About::Part,
            _ => About::Nothing,
        }
    }

    /// **The wire's code for why a search has no answer.** One arm a
    /// variant, no wildcard; where the search's word and the wire's
    /// differ the arm says which is which (the search's `no_pool` is the
    /// wire's `no_route` reason with the `no_pool` code).
    pub fn of_answer(answer: &NoAnswer) -> Code {
        match answer {
            NoAnswer::ZeroAmount => Code::ZeroAmount,
            NoAnswer::NothingToSell {
                pools_of_pair: true,
            } => Code::NothingToSell,
            NoAnswer::NothingToSell {
                pools_of_pair: false,
            } => Code::NothingToSellNoPool,
            NoAnswer::NoRoute => Code::NoPool,
            NoAnswer::NoCycle => Code::NoCycle,
            NoAnswer::NoDepth => Code::NoDepth,
            NoAnswer::LowLiquidity(_) => Code::LowLiquidity,
            NoAnswer::Fetching(fetching) if fetching.discovering => Code::Discovering,
            NoAnswer::Fetching(_) => Code::Fetching,
            NoAnswer::Gated => Code::RereadGate,
            NoAnswer::FilteredOut => Code::FilteredOut,
            NoAnswer::TransferGuard(_) => Code::TransferGuard,
            NoAnswer::Refused(refusal) => Code::of_unpriced(&refusal.why),
            NoAnswer::Declined(declined, _) => Code::of_guard(declined),
            NoAnswer::Unbuildable(_) => Code::Unbuildable,
            NoAnswer::WorkSpent => Code::WorkSpent,
            NoAnswer::GatedPast { .. } => Code::RereadLimit,
            NoAnswer::RereadBusy => Code::RereadBusy,
            NoAnswer::RereadUnanswered => Code::RereadUnanswered,
            NoAnswer::TokenProgramUnverified(_) => Code::TokenProgramUnverified,
        }
    }

    /// The code of a pool that did not price.
    pub fn of_unpriced(why: &Unpriced) -> Code {
        match why {
            Unpriced::Refused(refusal) => Code::of_refusal(refusal),
            Unpriced::Gated => Code::RereadGate,
        }
    }

    /// The code of a module's refusal to price. A mint that is not the
    /// pool's is a query that is no swap: `degenerate`.
    pub fn of_refusal(refusal: &Refusal) -> Code {
        match refusal {
            Refusal::NotHeld(_) => Code::NotHeld,
            Refusal::Absent(_) => Code::Absent,
            Refusal::NotThePool => Code::Degenerate,
            Refusal::Inactive(_) => Code::Inactive,
            Refusal::NoDepth => Code::NoDepth,
            Refusal::Unsupported(_) => Code::Unsupported,
            Refusal::Degenerate(_) => Code::Degenerate,
        }
    }

    /// The code of a trade the guard declined.
    pub fn of_guard(declined: &guard::Declined) -> Code {
        match declined {
            guard::Declined::Fee { .. } => Code::FeeOverLimit,
            guard::Declined::Impact { .. } => Code::ImpactOverLimit,
            guard::Declined::ImpactUnknown => Code::ImpactUnknown,
        }
    }

    /// **The wire's code for why a build declined.** One arm a variant, no
    /// wildcard. A leg's config that does not carry what it needs is a
    /// `satellite`, and a venue that pays only its signer a `wire` reason
    /// with the `recipient` code, as the build has always said them.
    pub fn of_declined(declined: &Declined) -> Code {
        match declined {
            Declined::Leg { why, .. } => Code::of_leg(why),
            Declined::PoolMissing(_) => Code::PoolMissing,
            Declined::TokenProgram(_) => Code::TokenProgram,
            Declined::SharedAccount(_) => Code::SharedAccount,
            Declined::WireLimit => Code::WireLimit,
            Declined::Wire(_) => Code::Wire,
            Declined::ProgramHopLimit => Code::ProgramHopLimit,
            Declined::TransferGuard(_) => Code::TransferGuard,
            Declined::PlatformFee(_) => Code::PlatformFee,
            Declined::ComputeBudget => Code::ComputeBudget,
            Declined::VenueNotAllowed(_) => Code::VenueNotAllowed,
            Declined::RouterConfig(_) => Code::RouterConfig,
            Declined::Unbuildable(_) => Code::Unbuildable,
            Declined::NoCycle => Code::NoCycle,
        }
    }

    /// The code of a leg its module did not build.
    pub fn of_leg(decline: &Decline) -> Code {
        match decline {
            Decline::Layout(_) => Code::Layout,
            Decline::Config(_) => Code::Satellite,
            Decline::ExactOutShape(_) => Code::ExactOutShape,
            Decline::Recipient(_) => Code::Recipient,
            Decline::NotHeld(_) => Code::NotHeld,
            Decline::Absent(_) => Code::Absent,
            Decline::Trader(_) => Code::VenueUnavailable,
        }
    }
}

/// **What `/ready` says without turning red**: one word a cause, in
/// `warning_codes` beside its sentence in `warnings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Warning {
    MemoryUnlimited,
    MemoryAccountedOnly,
    SubscriptionNarrowed,
    KeysLeftOut,
    ForksUnseen,
    FeedWithoutTransactions,
    FeedOnStandby,
    NodeFailing,
    PartialVaults,
    SnapshotLeftOut,
    SnapshotFailing,
    DirectoryUnavailable,
    DirectoryInMemory,
    Unclaimed,
    Unverified,
    Unroutable,
    HeldOut,
    Probation,
    SelfcheckBlind,
    SelfcheckDropping,
    SelfcheckOff,
    RentDeclines,
    LogBehind,
    BoundNear,
    JoinStalled,
    RowMisnumbered,
    /// The feed of record streams slots and says none confirmed: the
    /// self-check judges no fill.
    SelfcheckUnconfirmed,
    ChosenUnfollowed,
    /// The light profile: keys the feed subscribed that its provider
    /// never said it applied.
    SubscriptionUnanswered,
    /// `feed.transactions = true` was stated, venue accounts arrive and
    /// no transaction does.
    TransactionsUnseen,
    /// The file of builds an operator accepts (`verify.accept_file`) no
    /// longer reads: the last list it read is kept.
    AcceptUnread,
    /// A venue served on a build no list names, which the router proved
    /// itself.
    OwnProof,
    /// A venue held out for a build the router's own proof refused: its
    /// fills are not what the module quotes, or its swap fails.
    BuildRefused,
    /// The task that keeps readiness is late by a moment: its last verdict
    /// stands.
    VerdictLate,
    /// An account a venue's pool reads changed length, and no watch of
    /// its module claims it as it is now.
    Outgrown,
}

impl Warning {
    /// Every warning, in the order of the variants.
    pub const ALL: [Warning; 35] = [
        Warning::MemoryUnlimited,
        Warning::MemoryAccountedOnly,
        Warning::SubscriptionNarrowed,
        Warning::KeysLeftOut,
        Warning::ForksUnseen,
        Warning::FeedWithoutTransactions,
        Warning::FeedOnStandby,
        Warning::NodeFailing,
        Warning::PartialVaults,
        Warning::SnapshotLeftOut,
        Warning::SnapshotFailing,
        Warning::DirectoryUnavailable,
        Warning::DirectoryInMemory,
        Warning::Unclaimed,
        Warning::Unverified,
        Warning::Unroutable,
        Warning::HeldOut,
        Warning::Probation,
        Warning::SelfcheckBlind,
        Warning::SelfcheckDropping,
        Warning::SelfcheckOff,
        Warning::RentDeclines,
        Warning::LogBehind,
        Warning::BoundNear,
        Warning::JoinStalled,
        Warning::RowMisnumbered,
        Warning::SelfcheckUnconfirmed,
        Warning::ChosenUnfollowed,
        Warning::SubscriptionUnanswered,
        Warning::TransactionsUnseen,
        Warning::AcceptUnread,
        Warning::OwnProof,
        Warning::BuildRefused,
        Warning::VerdictLate,
        Warning::Outgrown,
    ];

    /// The warning's word. No wildcard.
    pub const fn code(self) -> &'static str {
        match self {
            Warning::MemoryUnlimited => "memory_unlimited",
            Warning::MemoryAccountedOnly => "memory_accounted_only",
            Warning::SubscriptionNarrowed => "subscription_narrowed",
            Warning::KeysLeftOut => "keys_left_out",
            Warning::ForksUnseen => "forks_unseen",
            Warning::FeedWithoutTransactions => "feed_without_transactions",
            Warning::FeedOnStandby => "feed_on_standby",
            Warning::NodeFailing => "node_failing",
            Warning::PartialVaults => "partial_vaults",
            Warning::SnapshotLeftOut => "snapshot_left_out",
            Warning::SnapshotFailing => "snapshot_failing",
            Warning::DirectoryUnavailable => "directory_unavailable",
            Warning::DirectoryInMemory => "directory_in_memory",
            Warning::Unclaimed => "unclaimed",
            Warning::Unverified => "unverified",
            Warning::Unroutable => "unroutable",
            Warning::HeldOut => "held_out",
            Warning::Probation => "probation",
            Warning::SelfcheckBlind => "selfcheck_blind",
            Warning::SelfcheckDropping => "selfcheck_dropping",
            Warning::SelfcheckOff => "selfcheck_off",
            Warning::RentDeclines => "rent_declines",
            Warning::LogBehind => "log_behind",
            Warning::BoundNear => "bound_near",
            Warning::JoinStalled => "join_stalled",
            Warning::RowMisnumbered => "row_misnumbered",
            Warning::SelfcheckUnconfirmed => "selfcheck_unconfirmed",
            Warning::ChosenUnfollowed => "chosen_unfollowed",
            Warning::SubscriptionUnanswered => "subscription_unanswered",
            Warning::TransactionsUnseen => "transactions_unseen",
            Warning::AcceptUnread => "accept_unread",
            Warning::OwnProof => "own_proof",
            Warning::BuildRefused => "build_refused",
            Warning::VerdictLate => "verdict_late",
            Warning::Outgrown => "outgrown",
        }
    }

    /// What the warning names beside itself. No wildcard.
    pub const fn about(self) -> About {
        match self {
            Warning::Unclaimed
            | Warning::Unverified
            | Warning::Unroutable
            | Warning::HeldOut
            | Warning::Probation
            | Warning::SelfcheckBlind
            | Warning::RowMisnumbered
            | Warning::OwnProof
            | Warning::BuildRefused
            | Warning::Outgrown => About::Venue,
            Warning::BoundNear => About::Part,
            Warning::MemoryUnlimited
            | Warning::MemoryAccountedOnly
            | Warning::SubscriptionNarrowed
            | Warning::KeysLeftOut
            | Warning::ForksUnseen
            | Warning::FeedWithoutTransactions
            | Warning::FeedOnStandby
            | Warning::NodeFailing
            | Warning::PartialVaults
            | Warning::SnapshotLeftOut
            | Warning::SnapshotFailing
            | Warning::DirectoryUnavailable
            | Warning::DirectoryInMemory
            | Warning::SelfcheckDropping
            | Warning::SelfcheckOff
            | Warning::RentDeclines
            | Warning::LogBehind
            | Warning::JoinStalled
            | Warning::SelfcheckUnconfirmed
            | Warning::ChosenUnfollowed
            | Warning::SubscriptionUnanswered
            | Warning::TransactionsUnseen
            | Warning::AcceptUnread
            | Warning::VerdictLate => About::Nothing,
        }
    }
}

/// **A code as it is written**: its word, and `:<name>` where it names a
/// part or a venue (`cannot_admit:store`, `unclaimed:KitWalk`).
pub fn written(code: &'static str, about: About, name: Option<&str>) -> String {
    match (about, name) {
        (About::Part | About::Venue, Some(name)) => format!("{code}:{name}"),
        _ => code.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_search::guard::Against;
    use dad_search::market::VenueIx;
    use dad_search::route::{DeclinedRoute, Dust, Fetching, Fixed, PoolRefusal};
    use dad_venue::{Address, VenueId};

    /// Where a code sits in [`Code::ALL`]. No wildcard: a code added
    /// without its place does not compile.
    fn place(code: Code) -> usize {
        match code {
            Code::BadRequest => 0,
            Code::QuoteMismatch => 1,
            Code::InvalidRouteTicket => 2,
            Code::RouteTicketMismatch => 3,
            Code::BadRecipient => 4,
            Code::ZeroAmount => 5,
            Code::PlatformFee => 6,
            Code::BadAddress => 7,
            Code::NoInstructions => 8,
            Code::BadData => 9,
            Code::MissingBudget => 10,
            Code::InvalidMessage => 11,
            Code::NoPool => 12,
            Code::NothingToSellNoPool => 13,
            Code::NoCycle => 14,
            Code::NotFound => 15,
            Code::MethodNotAllowed => 16,
            Code::RouteExpired => 17,
            Code::VenueRed => 18,
            Code::VenueUnverified => 19,
            Code::PoolMissing => 20,
            Code::Satellite => 21,
            Code::Layout => 22,
            Code::TokenProgram => 23,
            Code::SharedAccount => 24,
            Code::BodyTooLarge => 25,
            Code::TxWireLimit => 26,
            Code::Fetching => 27,
            Code::Discovering => 28,
            Code::RereadGate => 29,
            Code::NotHeld => 30,
            Code::Absent => 31,
            Code::NoDepth => 32,
            Code::NothingToSell => 33,
            Code::Inactive => 34,
            Code::Unsupported => 35,
            Code::Degenerate => 36,
            Code::Approx => 37,
            Code::Unservable => 38,
            Code::Incoherent => 39,
            Code::Unbuildable => 40,
            Code::FilteredOut => 41,
            Code::TransferGuard => 42,
            Code::LowLiquidity => 43,
            Code::ExactOutShape => 44,
            Code::WireLimit => 45,
            Code::Wire => 46,
            Code::Recipient => 47,
            Code::ProgramHopLimit => 48,
            Code::ComputeBudget => 49,
            Code::VenueNotAllowed => 50,
            Code::DarkTrader => 51,
            Code::FeeOverLimit => 52,
            Code::ImpactOverLimit => 53,
            Code::ImpactUnknown => 54,
            Code::Migrating => 55,
            Code::WorkSpent => 56,
            Code::NotAcknowledged => 57,
            Code::StoreCold => 58,
            Code::FeedSilent => 59,
            Code::FeedRefused => 60,
            Code::ClockMissing => 61,
            Code::RentUnreadable => 62,
            Code::SwapConfigUnusable => 63,
            Code::SwapPaused => 64,
            Code::SwapProgramUnverified => 65,
            Code::ProgramsUnread => 66,
            Code::RereadStalled => 67,
            Code::MemoryCapTooSmall => 68,
            Code::CannotAdmit => 69,
            Code::Overloaded => 70,
            Code::RequestDeadline => 71,
            Code::LogBehind => 72,
            Code::BlockhashUnavailable => 73,
            Code::ColdPathBusy => 74,
            Code::ColdPathBudget => 75,
            Code::DirectoryBusy => 76,
            Code::StreamCapacity => 77,
            Code::Rpc => 78,
            Code::ReadFailed => 79,
            Code::RouterConfig => 80,
            Code::Internal => 81,
            Code::RereadLimit => 82,
            Code::TokenProgramUnverified => 83,
            Code::StoreUnread => 84,
            Code::StoreBehind => 85,
            Code::ChosenUnread => 86,
            Code::RereadBusy => 87,
            Code::RereadUnanswered => 88,
            Code::VenueUnavailable => 89,
            Code::TraderUnread => 90,
        }
    }

    /// How a reason reads in the table: the word, `<sentence>`, `<flag>`
    /// or `<nothing>`.
    fn reason(code: Code) -> &'static str {
        reason_of(code.reason())
    }

    fn reason_of(reason: Reason) -> &'static str {
        match reason {
            Reason::Word(word) => word,
            Reason::Sentence => "<sentence>",
            Reason::Flag => "<flag>",
            Reason::Nothing => "<nothing>",
        }
    }

    /// **Every code, its status and its words, pinned**: the words clients
    /// match (`error` and a `reason` that is a word) are today's, and a
    /// code once given does not change. One row a code, in the order of
    /// [`Code::ALL`].
    const TABLE: [(Code, u16, &str, &str, &str); 91] = [
        (
            Code::BadRequest,
            400,
            "bad_request",
            "<sentence>",
            "bad_request",
        ),
        (
            Code::QuoteMismatch,
            400,
            "quote_mismatch",
            "<sentence>",
            "quote_mismatch",
        ),
        (
            Code::InvalidRouteTicket,
            400,
            "invalid_route_ticket",
            "<sentence>",
            "invalid_route_ticket",
        ),
        (
            Code::RouteTicketMismatch,
            400,
            "route_ticket_mismatch",
            "<sentence>",
            "route_ticket_mismatch",
        ),
        (
            Code::BadRecipient,
            400,
            "bad_recipient",
            "<sentence>",
            "bad_recipient",
        ),
        (
            Code::ZeroAmount,
            400,
            "declined",
            "zero_amount",
            "zero_amount",
        ),
        (
            Code::PlatformFee,
            400,
            "declined",
            "platform_fee",
            "platform_fee",
        ),
        (
            Code::BadAddress,
            400,
            "bad_address",
            "<sentence>",
            "bad_address",
        ),
        (
            Code::NoInstructions,
            400,
            "no_instructions",
            "<sentence>",
            "no_instructions",
        ),
        (Code::BadData, 400, "bad_data", "<sentence>", "bad_data"),
        (
            Code::MissingBudget,
            400,
            "missing_budget",
            "<sentence>",
            "missing_budget",
        ),
        (
            Code::InvalidMessage,
            400,
            "invalid_message",
            "<sentence>",
            "invalid_message",
        ),
        (Code::NoPool, 404, "declined", "no_route", "no_pool"),
        (
            Code::NothingToSellNoPool,
            404,
            "declined",
            "no_route",
            "nothing_to_sell",
        ),
        (Code::NoCycle, 404, "declined", "no_cycle", "no_cycle"),
        (
            Code::NotFound,
            404,
            "not_found",
            "no such route",
            "not_found",
        ),
        (
            Code::MethodNotAllowed,
            405,
            "method_not_allowed",
            "<nothing>",
            "method_not_allowed",
        ),
        (
            Code::RouteExpired,
            409,
            "route_expired",
            "Expired",
            "route_expired",
        ),
        (Code::VenueRed, 409, "venue_red", "<sentence>", "venue_red"),
        (
            Code::VenueUnverified,
            409,
            "venue_unverified",
            "<sentence>",
            "venue_unverified",
        ),
        (
            Code::PoolMissing,
            409,
            "declined",
            "pool_missing",
            "pool_missing",
        ),
        (Code::Satellite, 409, "declined", "satellite", "satellite"),
        (Code::Layout, 409, "declined", "layout", "layout"),
        (
            Code::TokenProgram,
            409,
            "declined",
            "token_program",
            "token_program",
        ),
        (
            Code::SharedAccount,
            409,
            "declined",
            "shared_account",
            "shared_account",
        ),
        (
            Code::BodyTooLarge,
            413,
            "body_too_large",
            "<sentence>",
            "body_too_large",
        ),
        (
            Code::TxWireLimit,
            413,
            "wire_limit",
            "<sentence>",
            "message_too_large",
        ),
        (
            Code::Fetching,
            422,
            "declined",
            "cold_unresolved",
            "fetching",
        ),
        (
            Code::Discovering,
            422,
            "declined",
            "cold_unresolved",
            "discovering",
        ),
        (Code::RereadGate, 422, "declined", "stale", "reread_gate"),
        (
            Code::NotHeld,
            422,
            "declined",
            "missing_account",
            "not_held",
        ),
        (Code::Absent, 422, "declined", "missing_account", "absent"),
        (Code::NoDepth, 422, "declined", "no_depth", "no_depth"),
        (
            Code::NothingToSell,
            422,
            "declined",
            "no_depth",
            "nothing_to_sell",
        ),
        (Code::Inactive, 422, "declined", "inactive", "inactive"),
        (
            Code::Unsupported,
            422,
            "declined",
            "unsupported",
            "unsupported",
        ),
        (
            Code::Degenerate,
            422,
            "declined",
            "degenerate",
            "degenerate",
        ),
        (Code::Approx, 422, "declined", "approx", "approx"),
        (
            Code::Unservable,
            422,
            "declined",
            "unservable",
            "unservable",
        ),
        (
            Code::Incoherent,
            422,
            "declined",
            "incoherent",
            "incoherent",
        ),
        (
            Code::Unbuildable,
            422,
            "declined",
            "unbuildable",
            "unbuildable",
        ),
        (
            Code::FilteredOut,
            422,
            "declined",
            "filtered_out",
            "filtered_out",
        ),
        (
            Code::TransferGuard,
            422,
            "declined",
            "transfer_guard",
            "transfer_guard",
        ),
        (
            Code::LowLiquidity,
            422,
            "declined",
            "low_liquidity",
            "low_liquidity",
        ),
        (
            Code::ExactOutShape,
            422,
            "declined",
            "exact_out_shape",
            "exact_out_shape",
        ),
        (Code::WireLimit, 422, "declined", "wire_limit", "wire_limit"),
        (Code::Wire, 422, "declined", "wire", "wire"),
        (Code::Recipient, 422, "declined", "wire", "recipient"),
        (
            Code::ProgramHopLimit,
            422,
            "declined",
            "program_hop_limit",
            "program_hop_limit",
        ),
        (
            Code::ComputeBudget,
            422,
            "declined",
            "compute_budget",
            "compute_budget",
        ),
        (
            Code::VenueNotAllowed,
            422,
            "declined",
            "<sentence>",
            "venue_not_allowed",
        ),
        (
            Code::DarkTrader,
            422,
            "declined",
            "dark_trader",
            "dark_trader",
        ),
        (
            Code::FeeOverLimit,
            422,
            "declined",
            "fee_over_limit",
            "fee_over_limit",
        ),
        (
            Code::ImpactOverLimit,
            422,
            "declined",
            "impact_over_limit",
            "impact_over_limit",
        ),
        (
            Code::ImpactUnknown,
            422,
            "declined",
            "impact_unknown",
            "impact_unknown",
        ),
        (Code::Migrating, 422, "declined", "migrating", "migrating"),
        (Code::WorkSpent, 422, "declined", "work_spent", "work_spent"),
        (
            Code::NotAcknowledged,
            422,
            "declined",
            "<flag>",
            "not_acknowledged",
        ),
        (
            Code::StoreCold,
            503,
            "not_ready",
            "<sentence>",
            "store_cold",
        ),
        (
            Code::FeedSilent,
            503,
            "not_ready",
            "<sentence>",
            "feed_silent",
        ),
        (
            Code::FeedRefused,
            503,
            "not_ready",
            "<sentence>",
            "feed_refused",
        ),
        (
            Code::ClockMissing,
            503,
            "not_ready",
            "<sentence>",
            "clock_missing",
        ),
        (
            Code::RentUnreadable,
            503,
            "not_ready",
            "<sentence>",
            "rent_unreadable",
        ),
        (
            Code::SwapConfigUnusable,
            503,
            "not_ready",
            "<sentence>",
            "swap_config_unusable",
        ),
        (
            Code::SwapPaused,
            503,
            "not_ready",
            "<sentence>",
            "swap_paused",
        ),
        (
            Code::SwapProgramUnverified,
            503,
            "not_ready",
            "<sentence>",
            "swap_program_unverified",
        ),
        (
            Code::ProgramsUnread,
            503,
            "not_ready",
            "<sentence>",
            "programs_unread",
        ),
        (
            Code::RereadStalled,
            503,
            "not_ready",
            "<sentence>",
            "reread_stalled",
        ),
        (
            Code::MemoryCapTooSmall,
            503,
            "not_ready",
            "<sentence>",
            "memory_cap_too_small",
        ),
        (
            Code::CannotAdmit,
            503,
            "not_ready",
            "<sentence>",
            "cannot_admit",
        ),
        (
            Code::Overloaded,
            503,
            "not_ready",
            "<sentence>",
            "overloaded",
        ),
        (
            Code::RequestDeadline,
            503,
            "not_ready",
            "<sentence>",
            "request_deadline",
        ),
        (
            Code::LogBehind,
            503,
            "not_ready",
            "<sentence>",
            "log_behind",
        ),
        (
            Code::BlockhashUnavailable,
            503,
            "not_ready",
            "<sentence>",
            "blockhash_unavailable",
        ),
        (
            Code::ColdPathBusy,
            503,
            "not_ready",
            "<sentence>",
            "cold_path_busy",
        ),
        (
            Code::ColdPathBudget,
            503,
            "not_ready",
            "<sentence>",
            "cold_path_budget",
        ),
        (
            Code::DirectoryBusy,
            503,
            "not_ready",
            "<sentence>",
            "directory_busy",
        ),
        (
            Code::StreamCapacity,
            503,
            "stream_capacity",
            "<sentence>",
            "stream_capacity",
        ),
        (Code::Rpc, 503, "rpc", "<sentence>", "rpc"),
        (
            Code::ReadFailed,
            503,
            "declined",
            "<sentence>",
            "read_failed",
        ),
        (
            Code::RouterConfig,
            503,
            "declined",
            "router_config",
            "router_config",
        ),
        (Code::Internal, 500, "internal", "<sentence>", "internal"),
        (Code::RereadLimit, 422, "declined", "stale", "reread_limit"),
        (
            Code::TokenProgramUnverified,
            409,
            "token_program_unverified",
            "<sentence>",
            "token_program_unverified",
        ),
        (
            Code::StoreUnread,
            503,
            "not_ready",
            "<sentence>",
            "store_unread",
        ),
        (
            Code::StoreBehind,
            503,
            "not_ready",
            "<sentence>",
            "store_behind",
        ),
        (
            Code::ChosenUnread,
            503,
            "not_ready",
            "<sentence>",
            "chosen_unread",
        ),
        (Code::RereadBusy, 422, "declined", "stale", "reread_busy"),
        (
            Code::RereadUnanswered,
            422,
            "declined",
            "stale",
            "reread_unanswered",
        ),
        (
            Code::VenueUnavailable,
            409,
            "declined",
            "venue_unavailable",
            "venue_unavailable",
        ),
        (
            Code::TraderUnread,
            503,
            "declined",
            "trader_unread",
            "trader_unread",
        ),
    ];

    #[test]
    fn every_code_has_a_status_and_its_words() {
        for (at, (code, status, error, word, code_word)) in TABLE.into_iter().enumerate() {
            assert_eq!(Code::ALL[at], code, "row {at}");
            assert_eq!(place(code), at, "{code:?}");
            assert_eq!(code.status(), status, "{code:?}");
            assert_eq!(code.error(), error, "{code:?}");
            assert_eq!(reason(code), word, "{code:?}");
            assert_eq!(code.code(), code_word, "{code:?}");
            // A decline writes its code; a red is written in `codes`.
            assert_eq!(code.writes_code(), error == "declined", "{code:?}");
            assert_eq!(
                code.body() == Body::NotReady,
                error == "not_ready",
                "{code:?}"
            );
        }
        // One code a word, but for an amount that buys nothing, which
        // keeps the reason of whether the pair has a pool.
        let mut words: Vec<_> = Code::ALL.iter().map(|c| c.code()).collect();
        words.sort_unstable();
        let twice: Vec<_> = words
            .windows(2)
            .filter(|w| w[0] == w[1])
            .map(|w| w[0])
            .collect();
        assert_eq!(twice, ["nothing_to_sell"]);
        let mut rows: Vec<_> = Code::ALL.iter().map(|c| c.row()).collect();
        rows.sort_unstable_by_key(|r| (r.status, r.error, r.code, reason_of(r.reason)));
        rows.dedup();
        assert_eq!(rows.len(), Code::ALL.len(), "two codes with one row");
        // The two bodies that are not the envelope.
        assert_eq!(Code::LowLiquidity.body(), Body::LowLiquidity);
        assert_eq!(Code::BodyTooLarge.body(), Body::Text);
        assert_eq!(Code::MethodNotAllowed.body(), Body::Empty);
        assert_eq!(Code::CannotAdmit.about(), About::Part);
        assert_eq!(
            written(
                Code::CannotAdmit.code(),
                Code::CannotAdmit.about(),
                Some("store")
            ),
            "cannot_admit:store"
        );
        assert_eq!(
            written(Code::StoreCold.code(), Code::StoreCold.about(), Some("x")),
            "store_cold"
        );
    }

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// **Each answer of the search that is no route, mapped to the wire**:
    /// the search's own label, then the wire's status, error, reason and
    /// code. Every search label is somebody's row here.
    #[test]
    fn every_answer_of_the_search_has_its_code() {
        let dust = Dust {
            pool: key(1),
            venue: VenueIx(1),
            hub_mint: key(2),
            hub_amount: 5_084_204,
        };
        let fee = guard::Declined::Fee {
            bps: 7_000,
            limit: 1_000,
            route: 0,
            step: 0,
            step_bps: 7_000,
        };
        let impact = guard::Declined::Impact {
            bps: 6_000,
            limit: 5_000,
            against: Against::Pair,
        };
        let refused = |why| {
            NoAnswer::Refused(PoolRefusal {
                pool: key(3),
                venue: VenueIx(2),
                why,
            })
        };
        let discovering = Fetching {
            discovering: true,
            ..Fetching::default()
        };
        let mut fetching = Fetching::default();
        fetching.accounts.push(key(4)).unwrap();
        let rows: Vec<(NoAnswer, &str, u16, &str, &str, &str)> = vec![
            (
                NoAnswer::ZeroAmount,
                "zero_amount",
                400,
                "declined",
                "zero_amount",
                "zero_amount",
            ),
            (
                NoAnswer::NothingToSell {
                    pools_of_pair: true,
                },
                "nothing_to_sell",
                422,
                "declined",
                "no_depth",
                "nothing_to_sell",
            ),
            (
                NoAnswer::NothingToSell {
                    pools_of_pair: false,
                },
                "nothing_to_sell",
                404,
                "declined",
                "no_route",
                "nothing_to_sell",
            ),
            (
                NoAnswer::NoRoute,
                "no_pool",
                404,
                "declined",
                "no_route",
                "no_pool",
            ),
            (
                NoAnswer::NoCycle,
                "no_cycle",
                404,
                "declined",
                "no_cycle",
                "no_cycle",
            ),
            (
                NoAnswer::NoDepth,
                "no_depth",
                422,
                "declined",
                "no_depth",
                "no_depth",
            ),
            (
                NoAnswer::LowLiquidity(dust),
                "low_liquidity",
                422,
                "declined",
                "low_liquidity",
                "low_liquidity",
            ),
            (
                NoAnswer::Fetching(fetching),
                "fetching",
                422,
                "declined",
                "cold_unresolved",
                "fetching",
            ),
            (
                NoAnswer::Fetching(discovering),
                "fetching",
                422,
                "declined",
                "cold_unresolved",
                "discovering",
            ),
            (
                NoAnswer::Gated,
                "reread_gate",
                422,
                "declined",
                "stale",
                "reread_gate",
            ),
            (
                NoAnswer::FilteredOut,
                "filtered_out",
                422,
                "declined",
                "filtered_out",
                "filtered_out",
            ),
            (
                NoAnswer::TransferGuard(key(5)),
                "transfer_guard",
                422,
                "declined",
                "transfer_guard",
                "transfer_guard",
            ),
            (
                refused(Unpriced::Refused(Refusal::NotHeld(key(6)))),
                "refused",
                422,
                "declined",
                "missing_account",
                "not_held",
            ),
            (
                refused(Unpriced::Refused(Refusal::Inactive("complete"))),
                "refused",
                422,
                "declined",
                "inactive",
                "inactive",
            ),
            (
                refused(Unpriced::Gated),
                "refused",
                422,
                "declined",
                "stale",
                "reread_gate",
            ),
            (
                NoAnswer::Declined(fee, DeclinedRoute::default()),
                "fee_over_limit",
                422,
                "declined",
                "fee_over_limit",
                "fee_over_limit",
            ),
            (
                NoAnswer::Declined(impact, DeclinedRoute::default()),
                "impact_over_limit",
                422,
                "declined",
                "impact_over_limit",
                "impact_over_limit",
            ),
            (
                NoAnswer::Declined(guard::Declined::ImpactUnknown, DeclinedRoute::default()),
                "impact_unknown",
                422,
                "declined",
                "impact_unknown",
                "impact_unknown",
            ),
            (
                NoAnswer::Unbuildable("wire_limit"),
                "unbuildable",
                422,
                "declined",
                "unbuildable",
                "unbuildable",
            ),
            (
                NoAnswer::WorkSpent,
                "work_spent",
                422,
                "declined",
                "work_spent",
                "work_spent",
            ),
            (
                NoAnswer::GatedPast {
                    behind: 6,
                    read: 64,
                },
                "reread_limit",
                422,
                "declined",
                "stale",
                "reread_limit",
            ),
            (
                NoAnswer::RereadBusy,
                "reread_busy",
                422,
                "declined",
                "stale",
                "reread_busy",
            ),
            (
                NoAnswer::RereadUnanswered,
                "reread_unanswered",
                422,
                "declined",
                "stale",
                "reread_unanswered",
            ),
            (
                NoAnswer::TokenProgramUnverified(key(7)),
                "token_program_unverified",
                409,
                "token_program_unverified",
                "<sentence>",
                "token_program_unverified",
            ),
        ];
        let mut labels: Vec<&str> = Vec::new();
        for (answer, label, status, error, word, code_word) in &rows {
            let code = Code::of_answer(answer);
            assert_eq!(answer.label(), *label, "{answer:?}");
            assert_eq!(
                (code.status(), code.error(), reason(code), code.code()),
                (*status, *error, *word, *code_word),
                "{answer:?}"
            );
            labels.push(label);
        }
        labels.sort_unstable();
        labels.dedup();
        let mut every = NoAnswer::LABELS.to_vec();
        every.sort_unstable();
        assert_eq!(labels, every, "a search label with no row");
        let _ = Fixed::<u8, 1>::new();
    }

    /// Each refusal of a module to price, mapped.
    #[test]
    fn every_refusal_has_its_code() {
        let rows = [
            (Refusal::NotHeld(key(1)), Code::NotHeld),
            (Refusal::Absent(key(1)), Code::Absent),
            (Refusal::NotThePool, Code::Degenerate),
            (Refusal::Inactive("x"), Code::Inactive),
            (Refusal::NoDepth, Code::NoDepth),
            (Refusal::Unsupported("x"), Code::Unsupported),
            (Refusal::Degenerate("x"), Code::Degenerate),
        ];
        assert_eq!(rows.len(), Refusal::LABELS.len());
        for (refusal, code) in rows {
            assert_eq!(Code::of_refusal(&refusal), code, "{refusal:?}");
        }
    }

    /// **Each decline of the assembler, mapped to the wire**: its label,
    /// then the wire's status, error, reason and code. Every label of
    /// [`Declined::LABELS`] is somebody's row.
    #[test]
    fn every_decline_of_the_assembler_has_its_code() {
        let leg = |why| Declined::Leg {
            route: 0,
            step: 0,
            why,
        };
        let rows = [
            (
                leg(Decline::Layout("x")),
                "layout",
                409,
                "declined",
                "layout",
                "layout",
            ),
            (
                leg(Decline::Config("x")),
                "config",
                409,
                "declined",
                "satellite",
                "satellite",
            ),
            (
                leg(Decline::ExactOutShape("x")),
                "exact_out_shape",
                422,
                "declined",
                "exact_out_shape",
                "exact_out_shape",
            ),
            (
                leg(Decline::Recipient("x")),
                "recipient",
                422,
                "declined",
                "wire",
                "recipient",
            ),
            (
                leg(Decline::NotHeld(key(1))),
                "not_held",
                422,
                "declined",
                "missing_account",
                "not_held",
            ),
            (
                leg(Decline::Absent(key(1))),
                "absent",
                422,
                "declined",
                "missing_account",
                "absent",
            ),
            (
                leg(Decline::Trader("x")),
                "trader",
                409,
                "declined",
                "venue_unavailable",
                "venue_unavailable",
            ),
            (
                Declined::PoolMissing(key(2)),
                "pool_missing",
                409,
                "declined",
                "pool_missing",
                "pool_missing",
            ),
            (
                Declined::TokenProgram(key(3)),
                "token_program",
                409,
                "declined",
                "token_program",
                "token_program",
            ),
            (
                Declined::SharedAccount(key(4)),
                "shared_account",
                409,
                "declined",
                "shared_account",
                "shared_account",
            ),
            (
                Declined::WireLimit,
                "wire_limit",
                422,
                "declined",
                "wire_limit",
                "wire_limit",
            ),
            (Declined::Wire("x"), "wire", 422, "declined", "wire", "wire"),
            (
                Declined::ProgramHopLimit,
                "program_hop_limit",
                422,
                "declined",
                "program_hop_limit",
                "program_hop_limit",
            ),
            (
                Declined::TransferGuard(key(5)),
                "transfer_guard",
                422,
                "declined",
                "transfer_guard",
                "transfer_guard",
            ),
            (
                Declined::PlatformFee("x"),
                "platform_fee",
                400,
                "declined",
                "platform_fee",
                "platform_fee",
            ),
            (
                Declined::ComputeBudget,
                "compute_budget",
                422,
                "declined",
                "compute_budget",
                "compute_budget",
            ),
            (
                Declined::VenueNotAllowed(VenueId(200)),
                "venue_not_allowed",
                422,
                "declined",
                "<sentence>",
                "venue_not_allowed",
            ),
            (
                Declined::RouterConfig("x"),
                "router_config",
                503,
                "declined",
                "router_config",
                "router_config",
            ),
            (
                Declined::Unbuildable("x"),
                "unbuildable",
                422,
                "declined",
                "unbuildable",
                "unbuildable",
            ),
            (
                Declined::NoCycle,
                "no_cycle",
                404,
                "declined",
                "no_cycle",
                "no_cycle",
            ),
        ];
        let mut labels = Vec::new();
        for (declined, label, status, error, word, code_word) in &rows {
            let code = Code::of_declined(declined);
            assert_eq!(declined.label(), *label, "{declined:?}");
            assert_eq!(
                (code.status(), code.error(), reason(code), code.code()),
                (*status, *error, *word, *code_word),
                "{declined:?}"
            );
            labels.push(*label);
        }
        assert_eq!(labels, Declined::LABELS);
    }

    /// The warnings' words, pinned, and what each names.
    #[test]
    fn every_warning_has_its_word() {
        let words: Vec<_> = Warning::ALL.iter().map(|w| w.code()).collect();
        assert_eq!(
            words,
            [
                "memory_unlimited",
                "memory_accounted_only",
                "subscription_narrowed",
                "keys_left_out",
                "forks_unseen",
                "feed_without_transactions",
                "feed_on_standby",
                "node_failing",
                "partial_vaults",
                "snapshot_left_out",
                "snapshot_failing",
                "directory_unavailable",
                "directory_in_memory",
                "unclaimed",
                "unverified",
                "unroutable",
                "held_out",
                "probation",
                "selfcheck_blind",
                "selfcheck_dropping",
                "selfcheck_off",
                "rent_declines",
                "log_behind",
                "bound_near",
                "join_stalled",
                "row_misnumbered",
                "selfcheck_unconfirmed",
                "chosen_unfollowed",
                "subscription_unanswered",
                "transactions_unseen",
                "accept_unread",
                "own_proof",
                "build_refused",
                "verdict_late",
                "outgrown",
            ]
        );
        let named: Vec<_> = Warning::ALL
            .iter()
            .filter(|w| w.about() != About::Nothing)
            .map(|w| written(w.code(), w.about(), Some("KitWalk")))
            .collect();
        assert_eq!(
            named,
            [
                "unclaimed:KitWalk",
                "unverified:KitWalk",
                "unroutable:KitWalk",
                "held_out:KitWalk",
                "probation:KitWalk",
                "selfcheck_blind:KitWalk",
                "bound_near:KitWalk",
                "row_misnumbered:KitWalk",
                "own_proof:KitWalk",
                "build_refused:KitWalk",
                "outgrown:KitWalk",
            ]
        );
    }
}
