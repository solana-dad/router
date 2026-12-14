//! What a provider says it can do.

/// What a provider can do beyond the baseline, as it says at start or as
/// a setting says for it. The baseline, every extra off
/// ([`Abilities::default`]), is what a provider that says nothing is
/// taken to do: each extra has a way without it but `transactions`, which
/// a router that follows vaults through them alone cannot do without.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Abilities {
    /// Transactions with their token balances. Without: vaults are
    /// followed by address where the router asks by address, and the
    /// checks that need transactions are off; a router that follows
    /// vaults through transactions alone does not start.
    pub transactions: bool,
    /// Block meta in the stream. Without: the blockhash is read.
    pub block_meta: bool,
    /// Each slot with its parent. Without: no slot is known lost.
    pub slot_parents: bool,
    /// Dead slots. Without: a dead fork's writes stay until written over.
    pub dead_slots: bool,
    /// One order of writes within a session. Without: at one slot the
    /// last write to arrive wins.
    pub write_order: bool,
    /// A write names its transaction. Without: every write is a boundary.
    pub cause: bool,
    /// The stream says in band which slots it lost. Without: a hole is
    /// found from a detach or a missing parent.
    pub gap_notice: bool,
    /// A block's transactions with their account lists. Without: a hole is
    /// repaired by reading again what is held.
    pub blocks: bool,
    /// A program's accounts by a byte comparison.
    pub program_scan: bool,
    /// A mint's pools in one call.
    pub market_lookup: bool,
    /// A rate-limited answer says how long to wait in milliseconds.
    /// Without: the standard header in seconds, else one second.
    pub retry_after_ms: bool,
    /// Decoded trades.
    pub trade_feed: bool,
    /// Each recent block's priority prices (`getBlockStats`). Without: the
    /// chain's price is read from the recent fees of a few accounts.
    pub block_stats: bool,
    /// How many slots back a new session can replay. Without: a reconnect
    /// is a hole, repaired.
    pub from_slot: Option<u64>,
    /// Accounts by address one subscription takes.
    pub max_keys: u32,
    /// Owner filters one subscription takes.
    pub max_owner_filters: u32,
    /// The largest message the stream sends.
    pub max_message_bytes: u32,
    /// The provider's own error codes that are worth asking again.
    /// Without: only a transport error, a timeout and a server error are.
    pub retry_codes: Vec<i64>,
}

impl Abilities {
    /// Accounts by address one subscription takes, unless the provider
    /// says more.
    pub const BASELINE_KEYS: u32 = 1_000;
    /// The largest message, unless the provider says otherwise: 64 MiB.
    pub const BASELINE_MESSAGE_BYTES: u32 = 64 << 20;

    /// Every extra off: 1,000 keys, one owner filter, 64 MiB messages.
    pub fn baseline() -> Abilities {
        Abilities {
            transactions: false,
            block_meta: false,
            slot_parents: false,
            dead_slots: false,
            write_order: false,
            cause: false,
            gap_notice: false,
            blocks: false,
            program_scan: false,
            market_lookup: false,
            retry_after_ms: false,
            trade_feed: false,
            block_stats: false,
            from_slot: None,
            max_keys: Self::BASELINE_KEYS,
            max_owner_filters: 1,
            max_message_bytes: Self::BASELINE_MESSAGE_BYTES,
            retry_codes: Vec::new(),
        }
    }
}

impl Default for Abilities {
    /// [`Abilities::baseline`].
    fn default() -> Abilities {
        Abilities::baseline()
    }
}
