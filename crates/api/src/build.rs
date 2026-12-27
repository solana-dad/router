//! **`/swap-instructions` (and `/swap`), as pure functions**: a request
//! read into what is to be built and how ([`read`]), the integrator's fee
//! and the slippage the routes are built with ([`BuildAsk::fee`],
//! [`BuildAsk::slippage_bps`]), a decline of the assembler written as the
//! wire says it ([`declined`]), and a route built written as the answer
//! clients have always parsed ([`answer`]).
//!
//! # What is read, in the order the router has always read it
//!
//! Everything a request says is read here, with nothing looked up for
//! it, so that a caller that reads it first answers a request that is
//! wrong with its 400 whether or not the router is ready:
//!
//! 1. `asLegacyTransaction` (`true` a 400), `userPublicKey` (alias
//!    `wallet`; required), `destinationTokenAccount` (alias `recipient`:
//!    the **wallet** that receives the output, the trader where it is not
//!    named), `txVersion` (1, or nothing; 0 is not served);
//! 2. the plan, by the first of: a `quoteResponse` sent back, read as a
//!    chain ([`crate::plan::pinned`]) and held to the request's
//!    `inputMint` and `outputMint` (`quote_mismatch`); a `routeTicket`,
//!    verified ([`Tickets`]), held to the request's mints
//!    (`route_ticket_mismatch`), its routes read on this build's venues,
//!    then held to the request's amount; else the pair, quoted for the build with
//!    the request's own fields, as `/quote` reads them, `minProfit` among
//!    them (beside a quote sent back or a ticket, which carry their own,
//!    a 400);
//! 3. `feeAccount` (alias `feeWallet`); a fee the quote priced is built as
//!    priced, and a request that contradicts it is a 400
//!    (`quote_mismatch`): no `feeAccount`, another `feeBps`, another side;
//! 4. the priority fee ([`crate::priority`]) and the tip: `tipWallet`
//!    with `tipLamports`, else a tip form of `prioritizationFeeLamports`
//!    to the build's tip account;
//! 5. what is new: `acknowledge` (the flags the client accepts),
//!    `userAccounts` (what the client knows of its own accounts), the
//!    limits a trade is held to.
//!
//! `wrapAndUnwrapSol` (alias `unwrapSol`) is on where it is not named;
//! `slippageBps`, where it is named, replaces a pinned plan's.

use dad_assembler::{BuildShape, Built, Declined, Fee, Tip, FEE_FROM_ANOTHER_WALLET};
use dad_search::guard::Limits;
use dad_search::route::{Ask, Flags};
use dad_venue::{Address, Decline, Mode};

use crate::codes::Code;
use crate::labels::Venues;
use crate::parse::{self, echoed, Refused};
use crate::priority::{self, PriorityAsk, Source};
use crate::quote::{self, QuoteAsk, FEE_ON_INPUT};
use crate::shapes::{BuildRequest, BuildResponse, TransactionConfig, UserAccount};
use crate::{buckets, costs, plan, PinnedRoutes, Plan, PricedFee, Ticket};

/// **What verifies a route ticket**: its signature, its shape and its
/// life, or the refusal (`invalid_route_ticket`, `route_expired`); then,
/// apart, its routes on this build's venues.
pub trait Tickets {
    fn verify(&self, ticket: &str) -> Result<Verified, Refused>;
}

/// **A ticket whose signature, shape and life verified**: the mints it
/// signs, as they were written, and its routes and flags read on this
/// build's venues, or why they do not read (`ticket dex`, ...). A build
/// holds the mints to the request before it reads the routes, as the
/// router has always done: a ticket of another mint is
/// `route_ticket_mismatch`, whatever its routes say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub input_mint: String,
    pub output_mint: String,
    pub ticket: Result<Ticket, Refused>,
}

/// A router that issues no ticket, and verifies none.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoTickets;

impl Tickets for NoTickets {
    fn verify(&self, _ticket: &str) -> Result<Verified, Refused> {
        Err(Refused::new(
            Code::InvalidRouteTicket,
            "tickets are disabled on this host",
        ))
    }
}

/// **What a build request is read with**: the build's venues, its
/// tickets, the account a tip named only by its lamports goes to, the
/// most pool quotes a pair's search may spend, and the limits a request
/// that names none is held to.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub venues: Venues<'a>,
    pub tickets: &'a dyn Tickets,
    pub tip_account: Address,
    pub work: u32,
    pub limits: Limits,
}

/// **What a build request asks**: the plan, the wallets, and how to build
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildAsk {
    pub plan: Plan,
    /// The wallet that trades and signs, and pays.
    pub trader: Address,
    /// The wallet the output goes to.
    pub recipient: Address,
    /// The integrator's wallet, where the request names one.
    pub fee_wallet: Option<Address>,
    /// The fee the request names (`feeBps`), and the one of a quote sent
    /// back that did not price it (`platformFee.feeBps` with no
    /// `feeMint`).
    pub fee_bps: Option<u16>,
    pub quoted_fee_bps: Option<u16>,
    pub fee_on_input: Option<bool>,
    /// A pair's fee, priced into its quote's amounts.
    pub pair_fee: Option<PricedFee>,
    /// A pair's amount, as the request named it.
    pub requested: Option<u64>,
    pub tip: Option<Tip>,
    pub priority: PriorityAsk,
    pub wrap_sol: bool,
    /// Answer the unsigned transaction too.
    pub serialize: bool,
    /// The slippage the request names, which replaces a pinned plan's.
    pub slippage_bps: Option<u32>,
    /// A pair's minimum profit, for an exact-in cycle.
    pub min_profit: Option<u64>,
    /// The top of a pair's size range, for an exact-in cycle.
    pub most: Option<u64>,
    /// The flags the client accepts.
    pub acknowledged: Flags,
    /// What the client says of its own accounts, in the order of their
    /// addresses' text.
    pub user_accounts: Vec<(Address, UserAccount)>,
    /// What a trade is held to.
    pub limits: Limits,
    /// `jitRouting`, where the request names it.
    pub jit_routing: Option<JitRouting>,
}

/// **Whether a split is sent as one `JIT` group** (SPEC §4.6.1): `Off`, the
/// routes as built; `Auto`, folded where the split's routes are one step
/// each on pools the swap program prices, else as built; `On`, folded or
/// refused. The router's `build.jit_routing` is the default and the
/// ceiling: where it is `off`, no request folds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JitRouting {
    Off,
    Auto,
    On,
}

impl JitRouting {
    /// The word's mode, any case; `None` for another word.
    ///
    /// ```
    /// use dad_api::build::JitRouting;
    /// assert_eq!(JitRouting::of("AUTO"), Some(JitRouting::Auto));
    /// assert_eq!(JitRouting::of("on"), Some(JitRouting::On));
    /// assert_eq!(JitRouting::of("off"), Some(JitRouting::Off));
    /// assert_eq!(JitRouting::of("yes"), None);
    /// ```
    pub fn of(word: &str) -> Option<JitRouting> {
        match word.to_ascii_lowercase().as_str() {
            "off" => Some(JitRouting::Off),
            "auto" => Some(JitRouting::Auto),
            "on" => Some(JitRouting::On),
            _ => None,
        }
    }
}

/// **A build request, read**, in the order of the [module](self), or the
/// answer it is refused with.
pub fn read(req: &BuildRequest, ctx: &Context<'_>) -> Result<BuildAsk, Refused> {
    let venues = &ctx.venues;
    parse::not_legacy(req.as_legacy_transaction)?;
    let trader = match req.user_public_key.as_deref() {
        None | Some("") => return Err(Refused::bad("userPublicKey is required")),
        Some(text) => parse::address(text, "userPublicKey")?,
    };
    let recipient = match req.destination_token_account.as_deref() {
        None => trader,
        Some(text) => parse::address(text, "destinationTokenAccount")?,
    };
    match req.tx_version {
        None | Some(1) => {}
        Some(0) => {
            return Err(Refused::bad(
                "txVersion 0 is not served: this router emits v1",
            ))
        }
        Some(v) => return Err(Refused::bad(format!("txVersion {v} does not exist: use 1"))),
    }
    let (priority, tip_form) = priority::read(
        req.prioritization_fee_lamports,
        req.transactions_fee_lamports,
        req.compute_unit_price_micro_lamports,
    );
    let limits = parse::limits(
        req.max_fee_bps,
        req.max_impact_bps,
        req.accept_unknown_impact,
        ctx.limits,
    );
    let mut pair_fee = None;
    let mut requested = None;
    if req.min_profit.is_some() && (req.quote_response.is_some() || req.route_ticket.is_some()) {
        return Err(Refused::bad(
            "minProfit is read with a pair: a quote sent back or a ticket carries its own",
        ));
    }
    if req.max_amount.is_some() && (req.quote_response.is_some() || req.route_ticket.is_some()) {
        return Err(Refused::bad(
            "maxAmount is read with a pair: a quote sent back or a ticket has its size",
        ));
    }
    let plan = if let Some(q) = req.quote_response.as_ref() {
        let routes = plan::pinned(q, venues)?;
        mismatch(req.input_mint.as_deref(), &q.input_mint, "inputMint")?;
        mismatch(req.output_mint.as_deref(), &q.output_mint, "outputMint")?;
        Plan::Pinned(routes)
    } else if let Some(text) = req.route_ticket.as_deref() {
        let verified = ctx.tickets.verify(text)?;
        let differs =
            |asked: Option<&str>, signed: &str| asked.is_some_and(|asked| asked != signed);
        if differs(req.input_mint.as_deref(), &verified.input_mint)
            || differs(req.output_mint.as_deref(), &verified.output_mint)
        {
            return Err(Refused::new(
                Code::RouteTicketMismatch,
                "ticket mints differ from the request",
            ));
        }
        let ticket = verified.ticket?;
        let routes = &ticket.routes;
        if let Some(amount) = req.amount {
            let signed = match routes.mode {
                Mode::ExactIn => routes.amount_in,
                Mode::ExactOut => routes.amount_out,
            };
            if signed != amount {
                return Err(Refused::new(
                    Code::RouteTicketMismatch,
                    "ticket amount differs from the request",
                ));
            }
        }
        Plan::Ticket(ticket)
    } else {
        let (ask, fee) = pair(req, ctx, limits)?;
        pair_fee = fee;
        requested = req.amount;
        Plan::Pair(ask)
    };
    let fee_wallet = req
        .fee_account
        .as_deref()
        .map(|text| parse::address(text, "feeAccount"))
        .transpose()?;
    // No route takes this fee: searching for one spends the request's work,
    // and answers that the work was spent.
    if pair_fee.is_some_and(|fee| !fee.on_input) && recipient != trader {
        return Err(declined(&FEE_FROM_ANOTHER_WALLET, venues));
    }
    let priced = match &plan {
        Plan::Pinned(routes) => routes.fee,
        Plan::Ticket(ticket) => ticket.routes.fee,
        Plan::Pair(_) => None,
    };
    if let Some(priced) = priced {
        let why = if fee_wallet.is_none() {
            Some("feeAccount is required: the quote priced a platform fee")
        } else if req.fee_bps.is_some_and(|bps| bps != priced.bps) {
            Some("feeBps differs from the platform fee the quote priced")
        } else if req.fee_on_input.is_some_and(|side| side != priced.on_input) {
            Some("feeOnInput differs from the side the quote priced the fee on")
        } else {
            None
        };
        if let Some(why) = why {
            return Err(Refused::new(Code::QuoteMismatch, why));
        }
    }
    let tip = match (req.tip_wallet.as_deref(), req.tip_lamports) {
        (Some(wallet), Some(lamports)) if lamports > 0 => Some(Tip {
            to: parse::address(wallet, "tipWallet")?,
            lamports,
        }),
        _ => tip_form.map(|lamports| Tip {
            to: ctx.tip_account,
            lamports,
        }),
    };
    let mut user_accounts = Vec::new();
    for (account, fact) in req.user_accounts.iter().flatten() {
        let account = account.parse::<Address>().map_err(|_| {
            Refused::bad(format!(
                "userAccounts: {} is not a base58 address",
                echoed(account)
            ))
        })?;
        user_accounts.push((account, *fact));
    }
    Ok(BuildAsk {
        plan,
        trader,
        recipient,
        fee_wallet,
        fee_bps: req.fee_bps,
        quoted_fee_bps: req
            .quote_response
            .as_ref()
            .and_then(|q| q.platform_fee.as_ref())
            .map(|fee| fee.fee_bps),
        fee_on_input: req.fee_on_input,
        pair_fee,
        requested,
        tip,
        priority,
        wrap_sol: req.wrap_and_unwrap_sol.unwrap_or(true),
        serialize: req.serialize.unwrap_or(false),
        slippage_bps: req.slippage_bps,
        min_profit: req.min_profit,
        most: req.max_amount,
        acknowledged: acknowledged(&req.acknowledge),
        user_accounts,
        limits,
        jit_routing: match req.jit_routing.as_deref() {
            None => None,
            Some(word) => Some(JitRouting::of(word).ok_or_else(|| {
                Refused::bad(format!(
                    "jitRouting: {} is not auto, on or off",
                    echoed(word)
                ))
            })?),
        },
    })
}

/// **`/quote` asked with its wallet** (`userPublicKey`): the quote and
/// its build in one call. The request is read as `/quote` reads it, with
/// its 400s, then as the build of its pair ([`read`]) with the build's
/// fields: no `quoteResponse` or `routeTicket` is read, and
/// `platformFeeBps` is the build's `feeBps` where it names none, which
/// needs the wallet it is paid to (`feeAccount`), as in a build. It
/// builds one swap: a request that names `next` is a 400.
pub fn read_quote(
    quote: &crate::shapes::QuoteRequest,
    mut build: BuildRequest,
    ctx: &Context<'_>,
) -> Result<BuildAsk, Refused> {
    quote::read_with(quote, &ctx.venues, ctx.work, ctx.limits)?;
    if !quote.next.is_empty() {
        return Err(Refused::bad("next: a quote that builds is one swap"));
    }
    build.quote_response = None;
    build.route_ticket = None;
    build.fee_bps = build.fee_bps.or(quote.platform_fee_bps);
    if build.fee_bps.is_some_and(|bps| bps > 0) && build.fee_account.is_none() {
        return Err(Refused::bad(
            "feeAccount is required: a quote built with a platform fee pays it to a wallet",
        ));
    }
    read(&build, ctx)
}

/// A `quoteResponse`'s mint against the request's, where the request
/// names one.
fn mismatch(asked: Option<&str>, quoted: &str, field: &str) -> Result<(), Refused> {
    match asked {
        Some(asked) if asked != quoted => Err(Refused::new(
            Code::QuoteMismatch,
            format!("quoteResponse.{field} differs from the request"),
        )),
        _ => Ok(()),
    }
}

/// **The pair, read as `/quote` reads it**: the search's ask, and the fee
/// it prices, only where the request names its wallet: no wallet, no fee
/// is taken.
fn pair(
    req: &BuildRequest,
    ctx: &Context<'_>,
    limits: Limits,
) -> Result<(Ask, Option<PricedFee>), Refused> {
    let required = |field: &str| Refused::bad(format!("{field} is required without quoteResponse"));
    let input_text = req
        .input_mint
        .as_deref()
        .ok_or_else(|| required("inputMint"))?;
    let output_text = req
        .output_mint
        .as_deref()
        .ok_or_else(|| required("outputMint"))?;
    let amount = req.amount.ok_or_else(|| required("amount"))?;
    let input = parse::address(input_text, "inputMint")?;
    let output = parse::address(output_text, "outputMint")?;
    let mode = parse::mode(req.swap_mode.as_deref())?;
    quote::check_min_profit(input, output, mode, req.min_profit.is_some())?;
    quote::check_size(input, output, mode, amount, req.max_amount)?;
    let bundle = req.for_jito_bundle == Some(true);
    let venues = quote::venue_set(&ctx.venues, &req.include_dex, &req.exclude_dex, bundle)?;
    let fee = match req.fee_account {
        Some(_) => PricedFee::resolve(mode, &input, req.fee_bps.unwrap_or(0), req.fee_on_input)?,
        None => None,
    };
    Ok((
        Ask {
            input,
            output,
            amount: quote::searched(mode, amount, fee),
            mode,
            slippage_bps: req
                .slippage_bps
                .unwrap_or(parse::SLIPPAGE_BPS)
                .min(parse::SLIPPAGE_MOST),
            max_steps: parse::steps(req.max_hops, req.only_direct_routes),
            venues,
            split: req.allow_split != Some(false),
            deposit: quote::deposit(mode, amount, fee),
            reserve_keys: req.reserve_keys.unwrap_or(0),
            limits,
            work: ctx.work,
            until: None,
            sample_deep: false,
        },
        fee,
    ))
}

/// The flags a client acknowledges, by their words; a word that is no
/// flag acknowledges nothing.
fn acknowledged(words: &[String]) -> Flags {
    let mut flags = Flags::NONE;
    for word in words {
        if let Some(at) = Flags::LABELS.iter().position(|label| label == word) {
            if let Some(flag) = Flags::ALL.get(at) {
                flags = flags.with(*flag);
            }
        }
    }
    flags
}

impl BuildAsk {
    /// **A pair's quote for the build**: the search's ask and what its
    /// answer is written with, the tip the build adds among it (its key
    /// is counted in the route's shape). `None` for a pinned plan or a
    /// ticket.
    pub fn pair(&self) -> Option<QuoteAsk> {
        match &self.plan {
            Plan::Pair(ask) => Some(QuoteAsk {
                ask: *ask,
                fee: self.pair_fee,
                requested: self.requested.unwrap_or(ask.amount),
                min_profit: self.min_profit,
                most: self.most,
                tip: self.tip.is_some(),
            }),
            Plan::Pinned(_) | Plan::Ticket(_) => None,
        }
    }

    /// **The slippage the routes are built with**: the request's, at most
    /// the whole amount, else the plan's.
    pub fn slippage_bps(&self, routes: &PinnedRoutes) -> u32 {
        self.slippage_bps
            .map_or(routes.slippage_bps, |bps| bps.min(parse::SLIPPAGE_MOST))
    }

    /// **The integrator's fee the routes are built with.**
    ///
    /// A fee the quote priced is built as priced, into the input the quote
    /// served, where the request names the wallet. Else a fee only the
    /// build asks for, more than nothing, where the request names the
    /// wallet: the request's `feeBps`, or the quote's; on the side asked,
    /// exact-out on the input (an exact-out fee on the output is the
    /// assembler's to decline), exact-in by default on an input of
    /// [`FEE_ON_INPUT`].
    pub fn fee(&self, routes: &PinnedRoutes) -> Option<Fee> {
        let wallet = self.fee_wallet?;
        if let Some(priced) = routes.fee {
            return Some(Fee {
                wallet,
                bps: priced.bps,
                on_input: priced.on_input,
                priced: Some(routes.amount_in),
            });
        }
        let bps = self
            .fee_bps
            .or(self.quoted_fee_bps)
            .filter(|bps| *bps > 0)?;
        let on_input = match routes.mode {
            Mode::ExactOut => self.fee_on_input.unwrap_or(true),
            Mode::ExactIn => self
                .fee_on_input
                .unwrap_or_else(|| FEE_ON_INPUT.contains(&routes.input)),
        };
        Some(Fee {
            wallet,
            bps,
            on_input,
            priced: None,
        })
    }
}

/// **A decline of the assembler, as the wire says it**: its code
/// ([`Code::of_declined`]), the account a leg did not find, the label of
/// a venue the deploy has no row for.
pub fn declined(declined: &Declined, venues: &Venues<'_>) -> Refused {
    let mut refused = Refused::new(Code::of_declined(declined), declined.to_string());
    match declined {
        Declined::VenueNotAllowed(venue) => {
            refused.detail = venues
                .label_by_id(*venue)
                .map_or_else(|| format!("venue {venue}"), str::to_string);
        }
        Declined::Leg {
            why: Decline::NotHeld(account) | Decline::Absent(account),
            ..
        } => refused.names().account = Some(*account),
        _ => {}
    }
    refused
}

/// **A recipient that is a token account**, which would receive the
/// output in an account of its own: 400 `bad_recipient`, in today's
/// sentence.
pub fn bad_recipient() -> Refused {
    Refused::new(
        Code::BadRecipient,
        "destinationTokenAccount is the WALLET that receives the output (the route delivers \
         to its associated token account), not a token account",
    )
}

/// **A pinned route through a venue held out of routes**: 409
/// `venue_red`, the sentence naming why it is held out.
pub fn venue_red(why: &str) -> Refused {
    Refused::new(Code::VenueRed, why)
}

/// **What a build's answer is written with beside the routes**: the
/// quote's id where the plan had none, the last block a serialized
/// transaction is valid to, where its price a unit came from, and the
/// flags the route was built with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildStamp {
    pub quote_id: u64,
    pub last_valid_block_height: Option<u64>,
    pub priority_source: Source,
    pub flags: Flags,
}

/// **A route built, written as `/swap-instructions` answers it**: its
/// instructions in their buckets ([`crate::buckets`]), the amounts the
/// routes were priced at, the fee in them, and the threshold the slippage
/// gives (where the build adds a fee the routes did not price, the
/// amounts and the bound the transaction holds: its least return
/// exact-in, its most input exact-out); the budgets and the header the build declares; the costs
/// ([`crate::costs`]); its id ([`crate::buckets::build_id`]). `internal`
/// for a build with no swap or no instruction of its own, which a build
/// never is.
pub fn answer(
    built: &Built,
    ask: &BuildAsk,
    routes: &PinnedRoutes,
    venues: &Venues<'_>,
    stamp: &BuildStamp,
) -> Result<BuildResponse, Refused> {
    let buckets = buckets::of(built)
        .ok_or_else(|| Refused::new(Code::Internal, "build without a swap instruction"))?;
    let build_id = buckets::build_id(&built.instructions)
        .ok_or_else(|| Refused::new(Code::Internal, "build without an authored instruction"))?;
    let slippage = ask.slippage_bps(routes);
    // A fee only the build asks for (none priced into the routes) changes
    // what the transaction takes and holds: its amounts and its bound are
    // the build's, never the quote's, which knew no fee.
    let unpriced = ask.fee(routes).is_some_and(|fee| fee.priced.is_none());
    let (amount_in, amount_out) = if unpriced {
        (built.amount_in, built.amount_out)
    } else {
        (routes.amount_in, routes.amount_out)
    };
    let partial = routes.mode == Mode::ExactIn
        && matches!(routes.routes.as_slice(), [route] if route.steps.len() == 1)
        && routes.requested.is_some_and(|asked| amount_in < asked);
    Ok(BuildResponse {
        compute_budget_instructions: Vec::new(),
        setup_instructions: buckets.setup,
        swap_instruction: buckets.swap,
        swap_instructions: buckets.swaps,
        cleanup_instruction: buckets.cleanup,
        other_instructions: buckets.other,
        address_lookup_table_addresses: Vec::new(),
        quote_id: routes
            .quote_id
            .clone()
            .unwrap_or_else(|| parse::quote_id(stamp.quote_id)),
        build_id,
        shape: built.shape.label().to_string(),
        in_amount: amount_in.to_string(),
        out_amount: amount_out.to_string(),
        other_amount_threshold: match routes.mode {
            Mode::ExactIn if unpriced || routes.cycle_profit().is_some() => built.min_return,
            Mode::ExactOut if unpriced => built.max_amount_in,
            _ => dad_tx::quote::threshold(routes.mode, amount_in, amount_out, slippage),
        }
        .to_string(),
        partial_fill: partial.then_some(true),
        requested_amount: routes
            .requested
            .filter(|_| partial)
            .map(|asked| asked.to_string()),
        spends_threshold: (routes.mode == Mode::ExactOut && built.shape != BuildShape::ExactOut)
            .then_some(true),
        swap_mode: parse::mode_word(routes.mode).to_string(),
        min_return: built.min_return,
        max_amount_in: built.max_amount_in,
        compute_units: built.compute_units,
        loaded_accounts_data_size: built.loaded_bytes,
        tx_version: "v1".to_string(),
        transaction_config: Some(TransactionConfig {
            priority_fee_lamports: built.config.priority_fee,
            compute_unit_limit: built.config.compute_unit_limit,
            loaded_accounts_data_size_limit: built.config.loaded_accounts_data_size_limit,
            heap_size: built.config.heap_size,
        }),
        swap_transaction: built.transaction.as_deref().map(dad_tx::wire::base64),
        last_valid_block_height: stamp.last_valid_block_height,
        route_plan: plan::route_plan(routes, venues),
        costs: costs::of(built, stamp.priority_source),
        flags: (!stamp.flags.is_empty())
            .then(|| stamp.flags.labels().map(str::to_string).collect()),
    })
}
