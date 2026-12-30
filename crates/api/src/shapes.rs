//! **Every shape of the wire**: what each path is asked and answers.
//!
//! Field names are camelCase but for `/ready`'s body, which has always been
//! snake_case; amounts are decimal text, so that a client in a language
//! whose numbers are doubles reads them whole; every field is written in
//! the order clients have always received it, and an optional field that
//! has nothing to say is left out. A field a client sends and no shape
//! names is ignored.
//!
//! What is new on an answer is a field of its own, left out where it has
//! nothing to say, after the fields that were there: an answer written by
//! these shapes with nothing new to say is, byte for byte, the answer
//! clients already parse.
//!
//! Some bodies were written as untyped JSON values, and go out with their
//! keys in the order they were inserted: the build of the router these
//! shapes replace keeps that order (`serde_json`'s `preserve_order`, which
//! another crate of the same build turns on), and its goldens are written
//! with it. They are an instruction ([`InstructionJson`], [`AccountJson`]),
//! the not-ready and dust error bodies ([`NotReadyBody`],
//! [`LowLiquidityBody`], [`Liquidity`]), the `/tx/v1` answer
//! ([`TxV1Answer`]), a stream's notices ([`Notice`]), and `/venues`, whose
//! rows ([`VenueRow`], [`Oracle`]) keep the order of the fields they were
//! made from. Each shape declares its fields in the order written.
//!
//! A request is read with the readers of [`lenient`]: a number
//! as a number or as text, a list as text with commas or as an array, a
//! switch in any of its spellings, everything the router took before
//! among them. A request that does not read is a 400 whose `reason` is the
//! reader's sentence, the router's own where it refused the same (the
//! page of [`lenient`] says the one exception). Addresses and amounts a
//! plan is built from are kept as their text, so that the request's
//! checks can name the field that does not read.

use std::collections::BTreeMap;

use serde::de::Deserializer;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Map, Value};

use dad_venue::Instruction;

use crate::lenient;

// ------------------------------------------------------------- /quote, in

/// **What `/quote` is asked**: a POST body, a GET query
/// ([`QuoteRequest::from_query`]), a stream's subscription.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteRequest {
    pub input_mint: String,
    /// Equal to `inputMint`: a cycle.
    pub output_mint: String,
    #[serde(deserialize_with = "lenient::amount")]
    pub amount: u64,
    /// `ExactIn` or `ExactOut`, in either case of its first letter.
    #[serde(default)]
    pub swap_mode: Option<String>,
    #[serde(default, deserialize_with = "lenient::number")]
    pub slippage_bps: Option<u32>,
    /// Minimum profit in atoms, for an exact-in cycle only.
    #[serde(default, deserialize_with = "lenient::number")]
    pub min_profit: Option<u64>,
    /// The top of the range an exact-in cycle's input is picked in, from
    /// `amount`: the router answers the input that pays most.
    #[serde(default, deserialize_with = "lenient::amount_opt")]
    pub max_amount: Option<u64>,
    /// A cycle's stream: the middle mints whose pools ring it, beside
    /// those of the mint with them.
    #[serde(default, deserialize_with = "lenient::names")]
    pub middle_mints: Vec<String>,
    #[serde(default, deserialize_with = "lenient::number")]
    pub max_hops: Option<u8>,
    /// Only these venues, by any of their spellings.
    #[serde(default, alias = "dexes", deserialize_with = "lenient::venues")]
    pub include_dex: Vec<String>,
    /// Never these venues.
    #[serde(default, alias = "excludeDexes", deserialize_with = "lenient::venues")]
    pub exclude_dex: Vec<String>,
    #[serde(default, deserialize_with = "lenient::switch")]
    pub only_direct_routes: Option<bool>,
    #[serde(default, deserialize_with = "lenient::number")]
    pub platform_fee_bps: Option<u16>,
    #[serde(default, deserialize_with = "lenient::switch")]
    pub fee_on_input: Option<bool>,
    #[serde(default, deserialize_with = "lenient::switch")]
    pub as_legacy_transaction: Option<bool>,
    #[serde(default, deserialize_with = "lenient::switch")]
    pub for_jito_bundle: Option<bool>,
    #[serde(default, deserialize_with = "lenient::switch")]
    pub allow_split: Option<bool>,
    /// Keys the client keeps for accounts of its own.
    #[serde(default, deserialize_with = "lenient::number")]
    pub reserve_keys: Option<u8>,
    /// The most the venues may keep of the trade, in basis points.
    #[serde(default, deserialize_with = "lenient::number")]
    pub max_fee_bps: Option<u16>,
    /// The most the trade may lose against a price of the pair.
    #[serde(default, deserialize_with = "lenient::number")]
    pub max_impact_bps: Option<u16>,
    /// A route whose impact nothing measures may be served.
    #[serde(default, deserialize_with = "lenient::switch")]
    pub accept_unknown_impact: Option<bool>,
    /// The amounts of the swaps of the same pair that follow this one in
    /// a bundle, in their order: each is quoted on the pools as the swaps
    /// before it leave them, in the answer's `next`.
    #[serde(default, deserialize_with = "lenient::amounts")]
    pub next: Vec<u64>,
}

impl BuildRequest {
    /// From a query string's pairs, decoded ([`lenient::query`]): what a
    /// `GET /quote` that names its wallet asks of the build.
    pub fn from_query<'a>(
        pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<BuildRequest, serde_json::Error> {
        serde_json::from_value(Value::Object(lenient::query(pairs)))
    }
}

impl QuoteRequest {
    /// From a query string's pairs, decoded ([`lenient::query`]).
    pub fn from_query<'a>(
        pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<QuoteRequest, serde_json::Error> {
        serde_json::from_value(Value::Object(lenient::query(pairs)))
    }
}

// ------------------------------------------------------------ /quote, out

/// **What `/quote` answers**, and the `quoteResponse` a build is sent
/// back, read leniently. A field this router added (here and in a step's
/// `swapInfo`) that does not read in a quote sent back is absent
/// ([`lenient::added`]): a build recomputes
/// what it needs of them and refuses nothing for them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteResponse {
    pub input_mint: String,
    #[serde(deserialize_with = "lenient::amount_text")]
    pub in_amount: String,
    pub output_mint: String,
    #[serde(deserialize_with = "lenient::amount_text")]
    pub out_amount: String,
    /// The least output (exact-in) or the most input (exact-out) the
    /// slippage and, for an exact-in cycle, the profit floor accept.
    #[serde(deserialize_with = "lenient::amount_text")]
    pub other_amount_threshold: String,
    /// The requested cycle profit, in atoms, if specified.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::amount_text_opt"
    )]
    pub min_profit: Option<String>,
    /// `ExactIn` or `ExactOut`.
    pub swap_mode: String,
    #[serde(deserialize_with = "lenient::count")]
    pub slippage_bps: u32,
    /// A fraction as decimal text, at most twelve decimals; `"0"` where
    /// nothing measured it.
    pub price_impact_pct: String,
    /// Each route's steps in order; a split's second route after the
    /// first, its first step carrying its share.
    pub route_plan: Vec<RoutePlanStep>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::number"
    )]
    pub context_slot: Option<u64>,
    /// Seconds.
    #[serde(default)]
    pub time_taken: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_fee: Option<PlatformFee>,
    /// Sixteen hexadecimal digits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_ticket: Option<String>,
    /// A buy past what a curve still sells: `inAmount` is what is taken,
    /// below `requestedAmount`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::switch"
    )]
    pub partial_fill: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::amount_text_opt"
    )]
    pub requested_amount: Option<String>,
    /// An exact-out route that spends `otherAmountThreshold`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::switch"
    )]
    pub spends_threshold: Option<bool>,
    /// The fees the venues of the trade keep, in basis points.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::added_number"
    )]
    pub fee_bps: Option<u16>,
    /// The impact and the price it is measured against; left out where
    /// nothing measured it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::added"
    )]
    pub price_impact: Option<PriceImpact>,
    /// The words a build must be sent to acknowledge.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::added"
    )]
    pub flags: Option<Vec<String>>,
    /// The pair is moving from a pool that stopped to its successor.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::added_switch"
    )]
    pub migrating: Option<bool>,
    /// Pools of the pair that did not price, and why.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::added"
    )]
    pub refusals: Option<Vec<RefusedPool>>,
    /// Routes the limits declined, offered after the one served.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::added"
    )]
    pub declined_routes: Option<Vec<DeclinedRoute>>,
    /// What is still being read for this pair.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::added"
    )]
    pub fetching: Option<Fetching>,
    /// Where the request named `next`: a quote for each swap that
    /// follows, in its order, on the pools as the swaps before it leave
    /// them, each a `quoteResponse` a build is sent. Never read back.
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub next: Option<Vec<QuoteResponse>>,
    /// Where the quote was asked with `userPublicKey`: what
    /// `/swap-instructions` answers for this very quote, built on the
    /// state it was priced on. Never read back.
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub build: Option<Box<BuildResponse>>,
}

/// One step of `routePlan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutePlanStep {
    pub swap_info: SwapInfo,
    /// The share of the input the route this step starts takes, rounded
    /// to a percent: 100 on every other step.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::number"
    )]
    pub percent: Option<u8>,
    /// The same share, exact, in basis points.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::number"
    )]
    pub bps: Option<u16>,
}

/// One swap of a route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapInfo {
    /// The pool.
    pub amm_key: String,
    /// The venue's name for people; a quote sent back must carry it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub input_mint: String,
    pub output_mint: String,
    #[serde(deserialize_with = "lenient::amount_text")]
    pub in_amount: String,
    #[serde(deserialize_with = "lenient::amount_text")]
    pub out_amount: String,
    /// The turns a walking pool's quote took: what its leg's compute is
    /// declared on.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::number"
    )]
    pub walk_steps: Option<u16>,
    /// What the venue kept, in atoms of `feeMint`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::added_amount_text"
    )]
    pub fee_amount: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::added"
    )]
    pub fee_mint: Option<String>,
    /// The slot of the pool's state the step was priced on.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::added_number"
    )]
    pub state_slot: Option<u64>,
    /// The venue is one this build serves only when asked for by name.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::added_switch"
    )]
    pub unverified: Option<bool>,
}

/// The integrator's fee a quote priced: `amount` of `feeMint`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformFee {
    #[serde(deserialize_with = "lenient::amount_text")]
    pub amount: String,
    #[serde(deserialize_with = "lenient::count")]
    pub fee_bps: u16,
    /// There when the quote's amounts have the fee in them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fee_mint: Option<String>,
}

/// An impact, and what it was measured against (`own`, `stopped`,
/// `pair`, `stated`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceImpact {
    pub bps: u16,
    pub against: String,
}

/// A pool of the pair that did not price.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefusedPool {
    pub amm_key: String,
    pub label: String,
    /// The code of why ([`Code::code`](crate::Code::code)).
    pub code: String,
    /// The account or the rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// A route the limits declined: its steps and amounts, and the measure
/// over the limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeclinedRoute {
    pub route_plan: Vec<RoutePlanStep>,
    pub in_amount: String,
    pub out_amount: String,
    pub fee_bps: u16,
    /// `fee_over_limit`, `impact_over_limit` or `impact_unknown`.
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub against: Option<String>,
}

/// What is still being read: the first accounts asked for, and whether a
/// mint's pools are being looked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fetching {
    pub accounts: Vec<String>,
    pub discovering: bool,
}

// ------------------------------------------------- /swap-instructions, in

/// **What `/swap-instructions` (and `/swap`) is asked**: a plan, by the
/// first of `quoteResponse`, `routeTicket`, or the pair to quote now, and
/// how to build it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildRequest {
    /// The wallet that trades and signs.
    #[serde(default, alias = "wallet")]
    pub user_public_key: Option<String>,
    #[serde(default)]
    pub quote_response: Option<QuoteResponse>,
    #[serde(default, alias = "unwrapSol", deserialize_with = "lenient::switch")]
    pub wrap_and_unwrap_sol: Option<bool>,
    /// The integrator's wallet the fee is paid to.
    #[serde(default, alias = "feeWallet")]
    pub fee_account: Option<String>,
    #[serde(default, deserialize_with = "lenient::number")]
    pub fee_bps: Option<u16>,
    #[serde(default, deserialize_with = "lenient::switch")]
    pub fee_on_input: Option<bool>,
    #[serde(default)]
    pub tip_wallet: Option<String>,
    #[serde(default, deserialize_with = "lenient::number")]
    pub tip_lamports: Option<u64>,
    #[serde(default)]
    pub prioritization_fee_lamports: Option<PriorityFee>,
    #[serde(default, deserialize_with = "lenient::number")]
    pub compute_unit_price_micro_lamports: Option<u64>,
    #[serde(default, deserialize_with = "lenient::switch")]
    pub as_legacy_transaction: Option<bool>,
    /// The **wallet** that receives the output, not a token account.
    #[serde(default, alias = "recipient")]
    pub destination_token_account: Option<String>,
    #[serde(default)]
    pub input_mint: Option<String>,
    #[serde(default)]
    pub output_mint: Option<String>,
    #[serde(default, deserialize_with = "lenient::amount_opt")]
    pub amount: Option<u64>,
    #[serde(default)]
    pub swap_mode: Option<String>,
    #[serde(default, deserialize_with = "lenient::number")]
    pub slippage_bps: Option<u32>,
    /// A pair's minimum profit in atoms, for an exact-in cycle only; a
    /// quote sent back carries its own.
    #[serde(default, deserialize_with = "lenient::number")]
    pub min_profit: Option<u64>,
    /// A pair's size range, from `amount`, for an exact-in cycle only.
    #[serde(default, deserialize_with = "lenient::amount_opt")]
    pub max_amount: Option<u64>,
    #[serde(default, deserialize_with = "lenient::number")]
    pub max_hops: Option<u8>,
    #[serde(default, alias = "dexes", deserialize_with = "lenient::venues")]
    pub include_dex: Vec<String>,
    #[serde(default, alias = "excludeDexes", deserialize_with = "lenient::venues")]
    pub exclude_dex: Vec<String>,
    #[serde(default, deserialize_with = "lenient::switch")]
    pub only_direct_routes: Option<bool>,
    #[serde(default, deserialize_with = "lenient::switch")]
    pub for_jito_bundle: Option<bool>,
    #[serde(default)]
    pub route_ticket: Option<String>,
    /// Answer the unsigned transaction too.
    #[serde(default, deserialize_with = "lenient::switch")]
    pub serialize: Option<bool>,
    #[serde(default, deserialize_with = "lenient::number")]
    pub tx_version: Option<u8>,
    /// The priority fee's total, by its older name.
    #[serde(default, deserialize_with = "lenient::number")]
    pub transactions_fee_lamports: Option<u64>,
    #[serde(default, deserialize_with = "lenient::switch")]
    pub allow_split: Option<bool>,
    /// `auto`, `on` or `off`: whether a split is sent as one `JIT` group,
    /// its pools priced by the swap program when it runs.
    #[serde(default)]
    pub jit_routing: Option<String>,
    #[serde(default, deserialize_with = "lenient::number")]
    pub reserve_keys: Option<u8>,
    /// The flags the client accepts, by their words.
    #[serde(default, deserialize_with = "lenient::names")]
    pub acknowledge: Vec<String>,
    /// What the client knows of its own accounts, by address.
    #[serde(default)]
    pub user_accounts: Option<BTreeMap<String, UserAccount>>,
    #[serde(default, deserialize_with = "lenient::number")]
    pub max_fee_bps: Option<u16>,
    #[serde(default, deserialize_with = "lenient::number")]
    pub max_impact_bps: Option<u16>,
    #[serde(default, deserialize_with = "lenient::switch")]
    pub accept_unknown_impact: Option<bool>,
}

/// **What `prioritizationFeeLamports` asks for**, in each of its forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriorityFee {
    /// A number, or a number's text: the total in lamports.
    Lamports(u64),
    /// `"auto"`, any case: the chain's price.
    Auto,
    /// `{"priorityLevelWithMaxLamports": {"maxLamports": n}}`: the chain's
    /// price, at most `n` lamports.
    AutoAtMost(u64),
    /// `{"jitoTipLamports": n}`, `n > 0`: a tip, and no priority fee.
    Tip(u64),
    /// `{"jitoTipLamportsWithPayer": {"lamports": n}}`, `n > 0`.
    TipWithPayer(u64),
    /// Any other form: it names no fee.
    Unread,
}

impl PriorityFee {
    /// The form a value has. An object is read for `jitoTipLamports`
    /// first, then `priorityLevelWithMaxLamports`, then
    /// `jitoTipLamportsWithPayer`: the first that names a fee is the
    /// answer, as the router has always read it.
    pub fn of(value: &Value) -> PriorityFee {
        fn whole(v: &Value) -> Option<u64> {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        }
        if let Some(n) = whole(value) {
            return PriorityFee::Lamports(n);
        }
        if let Some(text) = value.as_str() {
            return if text.eq_ignore_ascii_case("auto") {
                PriorityFee::Auto
            } else {
                PriorityFee::Unread
            };
        }
        let Some(object) = value.as_object() else {
            return PriorityFee::Unread;
        };
        if let Some(n) = object.get("jitoTipLamports").and_then(whole) {
            if n > 0 {
                return PriorityFee::Tip(n);
            }
        }
        if let Some(most) = object
            .get("priorityLevelWithMaxLamports")
            .and_then(|level| level.get("maxLamports"))
            .and_then(whole)
        {
            return PriorityFee::AutoAtMost(most);
        }
        if let Some(n) = object
            .get("jitoTipLamportsWithPayer")
            .and_then(|tip| tip.get("lamports"))
            .and_then(whole)
        {
            if n > 0 {
                return PriorityFee::TipWithPayer(n);
            }
        }
        PriorityFee::Unread
    }
}

impl<'de> Deserialize<'de> for PriorityFee {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<PriorityFee, D::Error> {
        Value::deserialize(d).map(|value| PriorityFee::of(&value))
    }
}

/// What a client says of one of its accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UserAccount {
    Exists,
    Absent,
    /// A wallet with lamports and no account data.
    SystemFunded,
}

// ------------------------------------------------ /swap-instructions, out

/// **What `/swap-instructions` answers**: the instructions in their
/// buckets, the amounts, the budget, and what the transaction costs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildResponse {
    /// Always empty: a version 1 message declares its budget in its header
    /// (`transactionConfig`).
    pub compute_budget_instructions: Vec<InstructionJson>,
    /// Before the first swap.
    pub setup_instructions: Vec<InstructionJson>,
    /// The first swap.
    pub swap_instruction: InstructionJson,
    /// Every swap, two for a split.
    pub swap_instructions: Vec<InstructionJson>,
    /// The first close of a token account after the swaps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup_instruction: Option<InstructionJson>,
    /// The rest, in order: later closes, the tip.
    pub other_instructions: Vec<InstructionJson>,
    /// Always empty: no lookup table is used.
    pub address_lookup_table_addresses: Vec<String>,
    pub quote_id: String,
    pub build_id: String,
    /// `token_exact_in`, `native_exact_in`, `exact_out` or
    /// `token_exact_in_split`.
    pub shape: String,
    pub in_amount: String,
    pub out_amount: String,
    pub other_amount_threshold: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial_fill: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_amount: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spends_threshold: Option<bool>,
    pub swap_mode: String,
    pub min_return: u64,
    pub max_amount_in: u64,
    pub compute_units: u32,
    pub loaded_accounts_data_size: u32,
    /// `v1`.
    pub tx_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transaction_config: Option<TransactionConfig>,
    /// The unsigned transaction, standard base64, when asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_transaction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_valid_block_height: Option<u64>,
    pub route_plan: Vec<RoutePlanStep>,
    pub costs: Costs,
    /// The flags the route was built with, acknowledged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<Vec<String>>,
}

/// **What the transaction costs beside the swap's input**, every amount in
/// lamports as decimal text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Costs {
    pub base_fee_lamports: String,
    pub priority_fee_lamports: String,
    /// `client`, `chain`, `floor`, `ceiling` or `none`.
    pub priority_fee_source: String,
    pub priority_fee_micro_lamports_per_cu: String,
    pub tip_lamports: String,
    /// What the accounts the transaction creates hold.
    pub rent_lamports: String,
    /// What its own closes give back of that.
    pub rent_refunded_lamports: String,
    /// `false`: `rentLamports` is the least it can be.
    pub rent_exact: bool,
    pub total_lamports: String,
}

/// **A version 1 message's header**: a field left out is not set, which the
/// runtime reads as zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransactionConfig {
    /// A total in lamports.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::number"
    )]
    pub priority_fee_lamports: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::number"
    )]
    pub compute_unit_limit: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::number"
    )]
    pub loaded_accounts_data_size_limit: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::number"
    )]
    pub heap_size: Option<u32>,
}

/// **An instruction**, as an answer writes it and `/tx/v1` reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstructionJson {
    #[serde(rename = "programId")]
    pub program_id: String,
    #[serde(default)]
    pub accounts: Vec<AccountJson>,
    /// Standard base64.
    #[serde(default)]
    pub data: String,
}

/// One account of an instruction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountJson {
    pub pubkey: String,
    #[serde(default, rename = "isSigner")]
    pub is_signer: bool,
    #[serde(default, rename = "isWritable")]
    pub is_writable: bool,
}

impl InstructionJson {
    /// An instruction as an answer writes it.
    pub fn of(ix: &Instruction) -> InstructionJson {
        InstructionJson {
            program_id: ix.program_id.to_string(),
            accounts: ix
                .accounts
                .iter()
                .map(|meta| AccountJson {
                    pubkey: meta.pubkey.to_string(),
                    is_signer: meta.is_signer,
                    is_writable: meta.is_writable,
                })
                .collect(),
            data: dad_tx::wire::base64(&ix.data),
        }
    }
}

// ----------------------------------------------------------------- /tx/v1

/// **What `/tx/v1` is asked**: instructions to put in an unsigned version
/// 1 transaction, as they are.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TxV1Request {
    pub payer: String,
    pub instructions: Vec<InstructionJson>,
    /// Base58.
    pub blockhash: String,
    #[serde(default)]
    pub config: TransactionConfig,
}

/// **What `/tx/v1` answers**, its keys in the order the router has always
/// written them (that of their names).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TxV1Answer {
    pub bytes: u64,
    pub instructions: u64,
    /// Standard base64.
    pub swap_transaction: String,
    pub tx_version: String,
}

// ------------------------------------------------------------ the errors

/// **An error**: `{error, reason, quoteId}`, and on a decline its `code`
/// and what the code names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorBody {
    pub error: String,
    pub reason: String,
    /// The request's own, but where a venue does not serve the wallet of a
    /// quote sent back or a ticket, or could not say: then that quote's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The account a `not_held` or `absent` decline is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The accounts a `fetching` decline is reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<String>>,
    /// The venue a `venue_unavailable` or `trader_unread` decline is
    /// about: the label routes carry, and `excludeDex` takes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<String>,
    /// A limit's decline: the trade's measure and the limit, in basis
    /// points, and what an impact was measured against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measure: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub against: Option<String>,
}

/// **A pair whose pools hold only dust**: the envelope with the number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LowLiquidityBody {
    pub error: String,
    pub reason: String,
    pub liquidity: Liquidity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// The deepest pool's side of the hub, in atoms of `hubMint`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Liquidity {
    pub venue: String,
    pub hub_mint: String,
    pub hub_amount: String,
}

/// **The router is not ready**: every red, its sentence in `reasons` and
/// its code at the same place in `codes`; `quoteId` before `reasons`, as
/// the router has always written them, and `codes` after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotReadyBody {
    pub error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_id: Option<String>,
    pub reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codes: Option<Vec<String>>,
}

// ----------------------------------------------------------------- /ready

/// **`/ready`'s body**, snake_case: 200 with `ready: true`, 503 with every
/// red.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadyBody {
    pub ready: bool,
    pub reasons: Vec<String>,
    /// There while the reread of what the store covers is behind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warming: Option<Warming>,
    /// Venues held out of routes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub red_pass: Vec<String>,
    /// Venues let back in, not yet proved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub probation: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Beside `reasons`, one code a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codes: Option<Vec<String>>,
    /// Beside `warnings`, one code a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning_codes: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<Memory>,
}

/// How far the reread is, and how far it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Warming {
    pub reread_done_to: u64,
    pub covered_since: u64,
}

/// **The memory**, as the ledger of bytes reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    /// Left out: no limit is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_bytes: Option<u64>,
    /// What the parts share.
    pub budget_bytes: u64,
    /// The bound of the states and accounts as it stands; left out: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_bound_bytes: Option<u64>,
    pub state_bytes: u64,
    /// The kernel's last figure; left out: none was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resident_bytes: Option<u64>,
    /// What the kernel's figure takes off the bound.
    pub cut_bytes: u64,
}

// ---------------------------------------------------------------- /venues

/// **`/venues`**: one row a module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VenuesBody {
    pub venues: Vec<VenueRow>,
}

/// A module, as `/venues` lists it: its keys, and its oracle's, in the
/// order they have always been written; the new ones after `oracle`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VenueRow {
    /// The label routes carry, and `includeDex` and `excludeDex` take.
    pub dex: String,
    pub aliases: Vec<String>,
    pub program_id: String,
    pub pricing: String,
    pub depth: String,
    pub exact_out: String,
    pub onchain_exact_out: String,
    pub split: String,
    pub wire_safe: bool,
    pub buildable: bool,
    pub servable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declined: Option<String>,
    pub max_age_slots: u64,
    pub indexed_pools: u64,
    pub oracle: Oracle,
    /// The deployed program is a build the module was proved on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
    /// How its steps go: in a route, or alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// The builds the module was proved on, by their hashes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proved_builds: Option<Vec<String>>,
    /// What the self-check says of the pools the chain trades on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routable: Option<String>,
    /// Pools held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pools: Option<u64>,
}

/// What the model of a venue measured against real fills.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Oracle {
    /// `nodata`, `green` or `red`.
    pub verdict: String,
    pub bars_since: String,
    pub model_bar_bps: u32,
    pub over_bar_bps: u32,
    pub drift_bar_bps: u32,
    pub model_floor_units: u32,
    pub fills: u64,
    pub model_n: u64,
    pub model_abs_max_bps: u64,
    pub model_over_max_bps: u64,
    pub drift_abs_max_bps: u64,
    pub wire_breaches: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breach: Option<String>,
    /// The last fills of the venue that passed a bar the router acts on
    /// (model or wire), newest last: what to replay where the verdict
    /// went to probation or red. Kept in memory since the router started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<OracleViolation>,
}

/// **One fill that passed a bar of its venue**, as the router acted on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OracleViolation {
    /// The transaction, in base58; from a provider's decoded trade only
    /// its first eight bytes are known, in hex and ending in `…`.
    pub signature: String,
    pub pool: String,
    pub slot: u64,
    /// `model` (the module's quote on the state before against the fill)
    /// or `wire` (what a build named against what the program took).
    pub axis: String,
    /// What the module quoted, or the build named, in atoms.
    pub quoted: String,
    /// What the chain did, in atoms.
    pub real: String,
    /// `quoted` over `real`, in basis points, signed.
    pub bps: i64,
}

// ---------------------------------------------------------- /quote/stream

/// **What a stream's client sends**, by its `op`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum StreamAsk {
    /// Ask for a quote and its changes; a live id is replaced.
    Subscribe(Box<Subscribe>),
    Unsubscribe {
        id: String,
    },
    Ping,
}

/// A subscription: its id, the step it asks for, and a quote's fields.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscribe {
    pub id: String,
    #[serde(default, deserialize_with = "lenient::number")]
    pub min_interval_ms: Option<u64>,
    /// Every other field, read as a [`QuoteRequest`] ([`Subscribe::quote`]).
    #[serde(flatten)]
    pub ask: Map<String, Value>,
}

impl Subscribe {
    /// The quote the subscription asks for.
    pub fn quote(&self) -> Result<QuoteRequest, serde_json::Error> {
        serde_json::from_value(Value::Object(self.ask.clone()))
    }

    /// The build it asks for, where it names its wallet (`userPublicKey`,
    /// alias `wallet`): its fields read as a [`BuildRequest`].
    pub fn build(&self) -> Result<Option<BuildRequest>, serde_json::Error> {
        if !self.ask.contains_key("userPublicKey") && !self.ask.contains_key("wallet") {
            return Ok(None);
        }
        serde_json::from_value(Value::Object(self.ask.clone())).map(Some)
    }
}

/// **A quote pushed, or the answer that stands for none**: `data` is the
/// body `/quote` would have answered, its bytes as they were written.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuoteFrame {
    /// `quote` or `no_quote`.
    pub op: String,
    pub id: String,
    pub seq: u64,
    pub slot: u64,
    /// A `no_quote`'s status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    pub data: Box<RawValue>,
}

/// **Every other frame the router sends**: `subscribed`, `unsubscribed`,
/// `pong`, `error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

// ---------------------------------------------------------------- tickets

/// **A route ticket's signed body**: version 2 one route in `plan`,
/// version 3 a split in `branches`, version 4 either with the `flags` the
/// route was served with and their `measured`, version 5 an exact-in cycle
/// with `minProfit` and the same flags and measures if flagged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketBody {
    pub v: u8,
    pub quote_id: String,
    pub input_mint: String,
    pub output_mint: String,
    /// `exactIn` or `exactOut`.
    pub swap_mode: String,
    pub amount_in: u64,
    pub amount_out: u64,
    pub slippage_bps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_profit: Option<u64>,
    pub expires_at_unix: u64,
    pub plan: Vec<TicketStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<Vec<TicketStep>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_fee: Option<TicketFee>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<TicketMeasured>,
}

/// One step of a ticket's route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketStep {
    /// The venue's label.
    pub dex: String,
    pub pool: String,
    pub input_mint: String,
    pub output_mint: String,
    pub input_amount: u64,
    pub output_amount: u64,
    /// A walking pool's turns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<u16>,
}

/// The fee a ticket's quote priced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketFee {
    pub fee_bps: u16,
    pub fee_on_input: bool,
}

/// What a flagged route measured when it was served.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketMeasured {
    pub fee_bps: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impact: Option<PriceImpact>,
}
