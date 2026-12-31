//! **The sentences an answer is written in**, as a dialect a build can
//! replace.
//!
//! A code is the truth an answer carries; its sentence is for a person.
//! Where clients match sentences (a not-ready reason, a warning), a build
//! that serves them gives its own [`Dialect`], which writes their words
//! for the same codes; the codes do not change. [`English`] is the
//! repository's.
//!
//! Two kinds of sentence:
//!
//! - an error's `reason` where it is a sentence ([`Reason::Sentence`] on
//!   [`Body::Envelope`] and [`Body::Text`]): the detail a request's checks
//!   wrote is the sentence (`slippageBps above 10000`); with none, the
//!   code's own. Two take the detail as their subject, as they always
//!   have: `venue_not_allowed` the venue's label (`<label> has no live
//!   row in the swap on-chain config`), `venue_red` what held the venue
//!   out (`the route uses a venue the price oracle holds out (<detail>):
//!   re-quote`);
//! - a red or a warning of readiness ([`Body::NotReady`], [`Warning`]): the
//!   code's own sentence, then `: ` and the detail when there is one
//!   (`feed silent: no slot for 61 s`).
//!
//! The English sentences are the router's own where it had them in English
//! (`store cold: no account frame from the stream yet`, `miss gate busy`,
//! `swap is paused on chain`). Three named what this repository does not
//! have: the node's provider (`rpc`, `read_failed`) and the store the
//! directory of pools was kept in (`directory_busy`). Here they say "the
//! node" and `directory busy`, which are true of this router, and a build
//! whose clients match the older words writes them in its dialect.

use dad_venue::Info;

use crate::codes::{Body, Code, Reason, Warning};

/// **The sentences of a build.** Each method has the repository's English
/// for a default: a dialect writes only what it changes.
pub trait Dialect: Send + Sync {
    /// The label a venue is written with in a route's steps and in
    /// `/venues`.
    fn venue_label(&self, info: &Info) -> &'static str {
        info.label
    }

    /// The sentence of `code`, with what the caller knows of it.
    fn sentence(&self, code: Code, detail: &str) -> String {
        English.sentence(code, detail)
    }

    /// The sentence of a warning.
    fn warning(&self, warning: Warning, detail: &str) -> String {
        English.warning(warning, detail)
    }
}

/// **The repository's sentences.**
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct English;

fn joined(own: &str, detail: &str) -> String {
    if detail.is_empty() {
        own.to_string()
    } else {
        format!("{own}: {detail}")
    }
}

impl English {
    /// A code's own sentence, with no detail. The match has no wildcard: a
    /// code without its sentence does not compile.
    pub const fn own(code: Code) -> &'static str {
        match code {
            Code::BadRequest => "the request does not read",
            Code::QuoteMismatch => "the request contradicts its quoteResponse",
            Code::InvalidRouteTicket => "the routeTicket does not verify",
            Code::RouteTicketMismatch => "the routeTicket differs from the request",
            Code::BadRecipient => {
                "destinationTokenAccount is the WALLET that receives the output, not a token account"
            }
            Code::ZeroAmount => "the amount is zero",
            Code::PlatformFee => "the platform fee does not fit the route as it was priced",
            Code::BadAddress => "not a base58 address",
            Code::NoInstructions => "instructions is empty: there is nothing to serialize",
            Code::BadData => "not standard base64",
            Code::MissingBudget => {
                "config.computeUnitLimit and config.loadedAccountsDataSizeLimit are required and nonzero: in a v1 message an absent limit reads as 0 at runtime, and the transaction could not execute"
            }
            Code::InvalidMessage => "could not serialize",
            Code::NoPool => "no pool joins the pair within the steps asked",
            Code::NothingToSellNoPool => "the amount buys nothing, and the pair has no pool",
            Code::NoCycle => "no cycle pays",
            Code::NotFound => "no such route",
            Code::MethodNotAllowed => "the path does not take this method",
            Code::RouteExpired => "the routeTicket expired: quote again",
            Code::VenueRed => "the route uses a venue held out of routes: re-quote",
            Code::VenueUnverified => {
                "the route uses a venue whose program is not a build it was proved on: quote again"
            }
            Code::TokenProgramUnverified => {
                "the route moves a token whose token program runs a build the router does not accept"
            }
            Code::PoolMissing => "a pool of the route is not held",
            Code::VenueUnavailable => "a venue of the route does not serve this wallet: quote again",
            Code::Satellite => "an account a leg reads does not carry what it needs",
            Code::Layout => "a pool's account does not read as its venue's, or not this way",
            Code::TokenProgram => "a mint's token program is not known",
            Code::SharedAccount => "the two routes of the split write one account",
            Code::BodyTooLarge => "Failed to buffer the request body: length limit exceeded",
            Code::TxWireLimit => {
                "the instructions do not fit a v1 message: split them; nothing was truncated"
            }
            Code::Fetching => "accounts of the route are being read",
            Code::Discovering => "the pools of a mint are being looked for",
            Code::RereadGate => "a pool of the pair is being read again",
            Code::RereadBusy => {
                "a pool of the pair is to be read again and the calls the node is asked a \
                 second are spent: ask again in a second"
            }
            Code::RereadUnanswered => {
                "a pool of the pair is to be read again and the node did not answer in time: \
                 ask again, the read goes on"
            }
            Code::RereadLimit => {
                "the pair has more pools the feed does not follow than one request reads"
            }
            Code::NotHeld => "an account a quote reads is not held",
            Code::Absent => "an account a quote reads is not on chain",
            Code::NoDepth => "no pool of the pair fills the amount",
            Code::NothingToSell => "the amount buys nothing from the pair's pools",
            Code::Inactive => "the pool does not trade now",
            Code::Unsupported => "a swap the venue's module does not price",
            Code::Degenerate => "a state or a query that is no swap",
            Code::Approx => "the venue is priced approximately, which is not served",
            Code::Unservable => "the venue's price is not one this router reproduces",
            Code::Incoherent => "the route's amounts do not chain",
            Code::Unbuildable => "the route does not build",
            Code::FilteredOut => "the venues asked for leave no pool",
            Code::TransferGuard => "the transfers of a mint of the route are stopped",
            Code::LowLiquidity => "the pair's pools hold only dust",
            Code::ExactOutShape => "the venue does not pin its output this way",
            Code::WireLimit => "the route is past what a message carries",
            Code::Wire => "the route does not go on the wire as it is",
            Code::Recipient => "the venue pays only the wallet that signs",
            Code::ProgramHopLimit => "more steps than the swap program runs",
            Code::ComputeBudget => "the route declares more compute than a transaction has",
            Code::VenueNotAllowed => "the venue has no live row in the swap on-chain config",
            Code::DarkTrader => "the venue prices this wallet with a fee the quote did not see",
            Code::FeeOverLimit => "the venues keep more of the trade than the limit",
            Code::ImpactOverLimit => "the trade loses more against a price of the pair than the limit",
            Code::ImpactUnknown => "nothing measures the trade's impact",
            Code::Migrating => "the pair is moving to a new pool",
            Code::WorkSpent => "the search spent its work before a route passed",
            Code::NotAcknowledged => "the route carries a flag the request did not acknowledge",
            Code::StoreCold => "store cold: no account frame from the stream yet",
            Code::FeedSilent => "feed silent: no slot",
            Code::FeedRefused => "feed refused the subscription after one narrowing",
            Code::ClockMissing => "no clock, or a clock 256 slots behind",
            Code::RentUnreadable => "the rent account gives no rate",
            Code::SwapConfigUnusable => "swap config not usable",
            Code::SwapPaused => "swap is paused on chain",
            Code::SwapProgramUnverified => {
                "the swap program's executable is not a build the router accepts"
            }
            Code::ProgramsUnread => "the programs the venues run are not all read yet",
            Code::RereadStalled => "the reread of the store is stalled with a backlog",
            Code::StoreUnread => "what the store holds is not read again yet",
            Code::ChosenUnread => "the pools of the chosen coins are not all read yet",
            Code::StoreBehind => "the store is behind the chain",
            Code::MemoryCapTooSmall => "the memory limit keeps less than 150 slots",
            Code::CannotAdmit => "a part of the memory refused to admit",
            Code::Overloaded => "overloaded",
            Code::RequestDeadline => "request deadline",
            Code::LogBehind => "log behind",
            Code::BlockhashUnavailable => "blockhash unavailable",
            Code::ColdPathBusy => "miss gate busy",
            Code::ColdPathBudget => "miss budget",
            Code::DirectoryBusy => "directory busy",
            Code::StreamCapacity => "the router is at its stream capacity",
            Code::Rpc => "destinationTokenAccount could not be read from the node",
            Code::TraderUnread => {
                "what a venue of the route must know of this wallet was not read: ask again"
            }
            Code::ReadFailed => "satellite account missing: the node's read failed",
            Code::RouterConfig => "the swap program's config cannot be used",
            Code::Internal => "internal error",
        }
    }

    /// A warning's own sentence. No wildcard.
    pub const fn own_warning(warning: Warning) -> &'static str {
        match warning {
            Warning::MemoryUnlimited => "no memory limit is set",
            Warning::MemoryAccountedOnly => {
                "the memory limit is held on what is counted, with no figure of the kernel's"
            }
            Warning::SubscriptionNarrowed => "the feed took a narrower subscription",
            Warning::KeysLeftOut => "keys past the feed's limit are streamed by nothing",
            Warning::ForksUnseen => "the feed says no parent of a slot",
            Warning::FeedWithoutTransactions => "the feed sends no transactions",
            Warning::FeedOnStandby => "the standby feed is in use",
            Warning::NodeFailing => "the node fails its reads",
            Warning::PartialVaults => "some vaults are not followed",
            Warning::SnapshotLeftOut => "the snapshot left accounts out",
            Warning::SnapshotFailing => "the snapshot is not written",
            Warning::DirectoryUnavailable => "the directory of pools cannot be read",
            Warning::DirectoryInMemory => "the directory of pools is kept in memory only",
            Warning::Unclaimed => "accounts no module claims",
            Warning::Unverified => "a venue's program is not a build it was proved on",
            Warning::Unroutable => "pools the chain trades that no route reaches",
            Warning::HeldOut => "a venue is held out of routes",
            Warning::Probation => "a venue is back in routes, not yet proved",
            Warning::SelfcheckBlind => "the self-check cannot see a venue's fills",
            Warning::SelfcheckDropping => "the self-check drops samples",
            Warning::SelfcheckOff => "the self-check is off",
            Warning::RentDeclines => "builds decline for rent",
            Warning::LogBehind => "the log is behind",
            Warning::BoundNear => "a part of the memory is near its bound",
            Warning::JoinStalled => "join stalled: builds authored and none joined",
            Warning::RowMisnumbered => {
                "a venue's row in the swap config carries another number than its module"
            }
            Warning::SelfcheckUnconfirmed => "the feed says no slot confirmed: no fill is judged",
            Warning::ChosenUnfollowed => {
                "accounts of the chosen coins are not in the feed's subscription"
            }
            Warning::SubscriptionUnanswered => {
                "the feed's provider never said it applied the subscription"
            }
            Warning::TransactionsUnseen => {
                "feed.transactions is stated and the feed streams no transaction"
            }
            Warning::OwnProof => {
                "a venue is served on a build no list names, which the router proved itself"
            }
            Warning::BuildRefused => "a venue's new build does not trade as its module says",
            Warning::AcceptUnread => {
                "the file of accepted builds does not read: its last list is kept"
            }
            Warning::VerdictLate => {
                "the task that keeps readiness is late: its last verdict stands"
            }
            Warning::Outgrown => "an account a pool reads is no longer the length its module reads",
        }
    }

    /// The sentence of `code`, as the page says.
    pub fn sentence(&self, code: Code, detail: &str) -> String {
        if !detail.is_empty() {
            match code {
                Code::VenueNotAllowed => {
                    return format!("{detail} has no live row in the swap on-chain config")
                }
                Code::VenueRed => {
                    return format!(
                        "the route uses a venue the price oracle holds out ({detail}): re-quote"
                    )
                }
                _ => {}
            }
        }
        match (code.body(), code.reason()) {
            (Body::NotReady, _) => joined(English::own(code), detail),
            (_, Reason::Sentence) if !detail.is_empty() => detail.to_string(),
            _ => English::own(code).to_string(),
        }
    }

    /// The sentence of a warning: its own, then the detail.
    pub fn warning(&self, warning: Warning, detail: &str) -> String {
        joined(English::own_warning(warning), detail)
    }
}

impl Dialect for English {}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_venue::Venue;

    /// A dialect that writes one sentence of its own and leaves the rest
    /// to the default.
    struct Plain;

    impl Dialect for Plain {
        fn sentence(&self, code: Code, detail: &str) -> String {
            match code {
                Code::StoreCold => format!("cold {detail}"),
                _ => English.sentence(code, detail),
            }
        }
    }

    #[test]
    fn every_code_and_warning_has_a_sentence() {
        for code in Code::ALL {
            assert!(!English::own(code).is_empty(), "{code:?}");
            assert!(!English.sentence(code, "").is_empty(), "{code:?}");
        }
        for warning in Warning::ALL {
            assert!(!English::own_warning(warning).is_empty(), "{warning:?}");
        }
    }

    /// A request's sentence is the request's; a red's detail follows its
    /// own sentence; a fixed word ignores the detail.
    #[test]
    fn a_detail_is_the_sentence_or_follows_it() {
        assert_eq!(
            English.sentence(Code::BadRequest, "slippageBps above 10000"),
            "slippageBps above 10000"
        );
        assert_eq!(
            English.sentence(Code::BadRequest, ""),
            "the request does not read"
        );
        assert_eq!(
            English.sentence(Code::FeedSilent, "for 61 s"),
            "feed silent: no slot: for 61 s"
        );
        assert_eq!(
            English.sentence(Code::StoreCold, ""),
            "store cold: no account frame from the stream yet"
        );
        assert_eq!(
            English.sentence(Code::NoPool, "x"),
            English::own(Code::NoPool)
        );
        assert_eq!(
            English.warning(Warning::BoundNear, "store"),
            "a part of the memory is near its bound: store"
        );
    }

    /// Where the older words named a provider or a store this router does
    /// not have, the English says what is true here.
    #[test]
    fn the_english_names_no_provider_and_no_store() {
        assert_eq!(
            English.sentence(Code::Rpc, ""),
            "destinationTokenAccount could not be read from the node"
        );
        assert_eq!(
            English.sentence(Code::ReadFailed, ""),
            "satellite account missing: the node's read failed"
        );
        assert_eq!(English.sentence(Code::DirectoryBusy, ""), "directory busy");
    }

    /// The sentences the router has always written in English, word for
    /// word: its reasons for the same causes do not change.
    #[test]
    fn todays_sentences_are_written_word_for_word() {
        let said = [
            (Code::VenueNotAllowed, "Kit Walk", "Kit Walk has no live row in the swap on-chain config"),
            (Code::VenueRed, "model 41 bps over a 25 bps bar", "the route uses a venue the price oracle holds out (model 41 bps over a 25 bps bar): re-quote"),
            (Code::StoreCold, "", "store cold: no account frame from the stream yet"),
            (Code::SwapConfigUnusable, "not read yet", "swap config not usable: not read yet"),
            (Code::SwapPaused, "", "swap is paused on chain"),
            (Code::BlockhashUnavailable, "", "blockhash unavailable"),
            (Code::ColdPathBusy, "", "miss gate busy"),
            (Code::ColdPathBudget, "", "miss budget"),
            (Code::StreamCapacity, "", "the router is at its stream capacity"),
            (Code::NotFound, "", "no such route"),
            (Code::BodyTooLarge, "", "Failed to buffer the request body: length limit exceeded"),
            (Code::NoInstructions, "", "instructions is empty: there is nothing to serialize"),
            (Code::BadRequest, "slippageBps above 10000", "slippageBps above 10000"),
        ];
        for (code, detail, sentence) in said {
            assert_eq!(English.sentence(code, detail), sentence, "{code:?}");
        }
        assert!(English::own(Code::MissingBudget).starts_with(
            "config.computeUnitLimit and config.loadedAccountsDataSizeLimit are required and nonzero"
        ));
    }

    /// A dialect changes a sentence and nothing else; a venue keeps its
    /// label unless a dialect says otherwise.
    #[test]
    fn a_dialect_writes_its_own_words_for_the_same_codes() {
        let plain: &dyn Dialect = &Plain;
        assert_eq!(plain.sentence(Code::StoreCold, "now"), "cold now");
        assert_eq!(
            plain.sentence(Code::StreamCapacity, ""),
            English.sentence(Code::StreamCapacity, "")
        );
        assert_eq!(
            plain.warning(Warning::SelfcheckOff, ""),
            "the self-check is off"
        );
        let info = dad_testkit::KIT_VAULTS.info();
        assert_eq!(plain.venue_label(info), info.label);
        assert_eq!(English.venue_label(info), "Kit Vaults");
    }
}
