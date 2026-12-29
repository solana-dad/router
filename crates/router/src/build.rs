//! **A build**: a plan made into an unsigned transaction for a wallet
//! ([`Router::build`]). The router never signs it and never sends it.
//!
//! What is built is the request's plan ([`dad_api::Plan`]):
//!
//! - **a pair**: quoted now by the very call a quote request is answered
//!   with ([`Router::quote_request`]), its record kept, with what the
//!   build says changes the transaction (the integrator's fee, a tip,
//!   another recipient, the wrap); the route it serves is built. Its flags
//!   are its answer's;
//! - **a route sent back** (`quoteResponse`): built as it is sent, never
//!   quoted again, each pool the one the router holds under its address.
//!   Its flags are not read from what the client sent: the route is
//!   priced again on the states held and held to the guard under the
//!   request's limits ([`dad_search::route::judge`]), so a fee edited out
//!   of it is still flagged, and a trade over a limit the request did not
//!   raise is declined;
//! - **a ticket**: its routes as signed, priced again and held to the
//!   guard as a route sent back is, under the request's limits but for a
//!   measure its signed flags say its quote was served over, which is
//!   held to the larger of the request's limit and what the ticket
//!   signed it measured, never left with no limit; its flags are those it
//!   carries and those the guard finds now.
//!
//! **No build takes a route a pool not read yet could beat.** A quote
//! with a route in memory is answered at once, its ticket with it, while
//! what its coins miss is read behind it. The quote a build of a pair
//! makes never takes that answer: it waits for the read. A ticket or a
//! route sent back whose pair has a coin not looked for in full waits for
//! that read the same way, within `request.cold_ms`, and is then judged
//! on what it brought: against the pair's price a deeper pool now gives,
//! a thin route is declined. Where the wait stops before the read lands
//! (past the deadline, every flight taken, the read failed), the build is
//! answered `discovering`, never built.
//!
//! A route through a venue held out of routes is refused 409
//! `venue_unverified`, and one that moves a token of a token program held
//! out 409 `token_program_unverified`: before anything is read for it,
//! and again where
//! its instructions are made, from the one load of the guard's verdicts
//! they are made in ([`Router::held`]), so that a venue whose program is
//! written while the build reads the wallet or waits for a coin is not
//! built through. A route that carries a flag is built only where
//! the request acknowledges every flag (`acknowledge`), else 422
//! `declined`, the flag, `not_acknowledged`.
//!
//! **A venue that does not serve the wallet** ([`Decline::Trader`]) is
//! declined 409 `venue_unavailable`, the answer naming it. A pair is first
//! tried again, once: the same request for the same wallet, quoted and
//! built with that venue left out, on the venues, limits and flags it was
//! asked with, within the same deadline. Where no other route is built the
//! first decline is the answer, but for a failure of the router's own (a
//! 5xx) and a recipient found no wallet, which are said as they are. A
//! route sent back or a ticket is never changed: its client quotes again
//! without the venue, and chooses.
//!
//! **A venue whose word on the wallet is not known.** A pool names the
//! trader's accounts its leg must know to say whether its venue serves the
//! wallet ([`dad_venue::Pool::trader_needs`]). Each is read for the build,
//! in its one call, whatever `userAccounts` says and with
//! `build.read_wallet` off too; not on chain is an answer. Where one was
//! not read (the call failed or came late, its answer lacks the account,
//! or is of a slot more than [`NEED_BEHIND_MOST`] behind the head), no leg
//! of that pool is built: 503 `trader_unread`, the answer naming the venue
//! and no account. It is not the venue's refusal, and asking again may
//! pass. A pair is tried again without the venue as above, the one second
//! try there is; a route sent back or a ticket is not changed. The call
//! waits half the time the build has left at most, so that the second try,
//! or the answer, has the rest.
//!
//! No other decline is tried again.
//!
//! **What is known of the wallet** comes from this request alone, never
//! from one before it: with `userAccounts`, what they say, and nothing
//! is read but what a venue must know of the trader (above); else
//! (`build.read_wallet`, on by default) the route is built
//! once with nothing known, which names every account it asks about, any
//! account a leg needed that the router does not hold, and the trader's
//! own accounts the legs read (a venue's account of the trader's volume,
//! [`dad_venue::Pool::trader_reads`]), and those are read in **one call** on the immediate lane, within the build's
//! deadline; the route is then built once more with what was read. A
//! read that fails or comes late leaves everything not known: the route
//! is built once more from what is held, so that this build too is made
//! in a load of the guard's verdicts taken after the wait.
//!
//! **Another recipient is a wallet.** `destinationTokenAccount` names the
//! wallet the output goes to, paid into its associated account. Where a
//! request names one other than the trader, its own account is read, in
//! the wallet's one call, or alone where nothing else of the wallet is
//! read: an account of a token program that is not a multisig (a token
//! account, a mint) is refused 400 `bad_recipient`, since the output
//! would land in an associated account it owns, out of the wallet's reach;
//! and where that read fails or comes late, the build is refused 503
//! `rpc`, never paid blind. Where an account a venue must know was not
//! read either, the build is refused for that venue instead
//! (`trader_unread`), so that a pair has its second try: that one reads the
//! recipient itself and builds only where it is found a wallet, else it is
//! refused `rpc` or `bad_recipient`, which is the answer. The
//! integrator's `feeAccount` is a wallet too: where the build reads the wallet, it reads that account in the
//! same call, and a token account there is declined `platform_fee`, its
//! fee would land in an associated account the token account owns.
//!
//! **Nothing on a build's path asks the node** but that one read of the
//! wallet (or of another recipient alone), and the read of what a coin of
//! its pair misses, where it was not looked for in full: the
//! transaction's bytes, where the request asks for them
//! (`serialize`), are made on the blockhash the router holds, and a
//! priority fee the request delegates (`"auto"`) is the chain's price it
//! holds, which a task of the router keeps fresh ([`BLOCKHASH_EVERY`],
//! [`PRICE_EVERY`]). Where no blockhash is held with enough of its life
//! left ([`BLOCKHASH_LEAST_LEFT`]), a route that builds is
//! answered 503 `blockhash_unavailable`. A build with `userAccounts` of
//! coins the router holds, paying the trader, makes no call to the node,
//! but where a venue of its route must know an account of the trader's.

use std::time::{Duration, Instant};

use dad_api::build::{BuildStamp, JitRouting};
use dad_api::flags;
use dad_api::labels::Venues;
use dad_api::parse::Refused;
use dad_api::priority::{self, Market as Price, Source};
use dad_api::{plan, Code, PinnedRoutes, Plan};
use dad_assembler::{BuildScratch, Built, Declined, NoFacts, Planned, Request, WalletFacts};
use dad_search::guard::{Limits, Measured};
use dad_search::market::{Edges, Market, Pinned, Reading, VenueIx};
use dad_search::route::{
    judge, walk, Answer, Ask, Fixed, Flags, Judged, NoAnswer, Route, Routes, Scratch, Step,
    Unjudged, VenueSet, ROUTE_WALK,
};
use dad_source::{Blockhash, Lane};

use dad_tx::wire::Version;
use dad_venue::{Accounts, Address, Decline, Mode};

use crate::extras::{BuildRecord, Made};
use crate::quote::{Asked, Facts, Kind, Quoted};
use crate::tasks::cold::within;
use crate::wallet::{self, Over};
use crate::Router;

pub use crate::tasks::fresh::{
    blocks_left, price_at, price_of_window, slots_in, BLOCKHASH_EVERY, BLOCKHASH_LEAST_LEFT,
    BLOCKHASH_LIFE, BLOCKHASH_MOST_AGE, PRICE_EVERY, PRICE_MOST_AGE, PRICE_PERCENTILE, PRICE_PROBE,
};
pub use dad_api::build::BuildAsk;

/// The most steps of the search of the pair a route this build did not
/// quote trades, which its wait asks: a pinned route's pair reference's.
const PAIR_STEPS: u8 = 3;

/// **How far behind the head a read of an account a leg must know may
/// be**, in slots, counted from the head when it is asked: past it the
/// node is behind, and what it says of the account is not known now.
pub const NEED_BEHIND_MOST: u64 = 8;

/// **The least price a compute unit a build asks of the chain**
/// (`prioritizationFeeLamports: "auto"`), in micro-lamports: today's
/// floor. Where the chain's price is not known (none read, or read over
/// [`PRICE_MOST_AGE`] ago), or is not above it, an `"auto"` build is
/// priced at it, said `floor`.
pub const PRIORITY_FLOOR_MICRO_LAMPORTS: u64 = 10_000;

/// **The most price a compute unit a build asks of the chain**, in
/// micro-lamports: today's ceiling, over which the chain's price is cut,
/// said `ceiling`.
pub const PRIORITY_CEILING_MICRO_LAMPORTS: u64 = 1_000_000;

/// **The chain's price a compute unit a build is made with**, from what
/// was read of it (`None`: nothing, or only zeros): at least the floor and
/// at most the ceiling, and which of them it is.
pub fn chain_price(read: Option<u64>) -> Price {
    match read {
        Some(price) if price > PRIORITY_CEILING_MICRO_LAMPORTS => Price {
            micro_lamports: PRIORITY_CEILING_MICRO_LAMPORTS,
            source: Source::Ceiling,
        },
        Some(price) if price > PRIORITY_FLOOR_MICRO_LAMPORTS => Price {
            micro_lamports: price,
            source: Source::Chain,
        },
        _ => Price {
            micro_lamports: PRIORITY_FLOOR_MICRO_LAMPORTS,
            source: Source::Floor,
        },
    }
}

/// **A route built**: the assembler's answer, the routes it was built
/// from (as `/swap-instructions` writes them), and what the answer is
/// written with beside them.
#[derive(Debug, Clone)]
pub struct Building {
    pub built: Built,
    pub routes: PinnedRoutes,
    pub stamp: BuildStamp,
    /// The calls the build answered made to the node for the wallet's
    /// accounts: one at most; none with `userAccounts` paying the trader,
    /// where no venue must know an account of the trader's.
    pub reads: u32,
    /// A pair's quote, the one the routes built were served by: what
    /// `/quote` asked with its wallet answers beside the build.
    pub quoted: Option<Box<Quoted>>,
}

/// **Why a build was not made**: refused before the assembler, declined by
/// it, or through a venue that must know an account of the trader's no
/// read answered.
#[derive(Debug)]
enum Fail {
    Refused(Refused),
    Declined(Declined),
    Unread(VenueIx),
}

impl From<Refused> for Fail {
    fn from(refused: Refused) -> Fail {
        Fail::Refused(refused)
    }
}

/// **A build refused**, and the venue a second try leaves out: the one that
/// does not serve its wallet, or whose word on it is not known, where that
/// is why.
struct Unmade {
    refused: Refused,
    without: Option<VenueIx>,
}

impl From<Refused> for Unmade {
    fn from(refused: Refused) -> Unmade {
        Unmade {
            refused,
            without: None,
        }
    }
}

/// The routes to build, by the pools the router holds, and their flags.
struct Chosen {
    routes: PinnedRoutes,
    steps: Routes,
    flags: Flags,
    quote_id: Option<u64>,
    /// The fee a build's policy set for a pair whose request names none,
    /// priced into its quote.
    policy: Option<dad_assembler::Fee>,
    /// A pair's quote, as it was served.
    quoted: Option<Box<Quoted>>,
}

type BuildPins = Fixed<Option<dad_index::IndexPin>, { dad_assembler::STEPS_ALL }>;

impl Router {
    /// **Builds `ask`'s plan** for its wallet: see the [module](self).
    /// Refused as the wire refuses it: 503 `not_ready` while the router is
    /// red; the plan's own refusals; the assembler's declines, by their
    /// codes.
    pub async fn build(&self, ask: &BuildAsk) -> Result<Building, Refused> {
        if self.ctx.extras.observers.is_empty() {
            return self.making(ask).await;
        }
        let begun = Instant::now();
        let made = self.making(ask).await;
        self.tell_built(ask, &made, begun.elapsed());
        made
    }

    /// Tells the build's observers of a build, off the thread that answers.
    fn tell_built(&self, ask: &BuildAsk, made: &Result<Building, Refused>, took: Duration) {
        let (quote_id, made) = match made {
            Ok(m) => {
                let built = &m.built;
                let bytes = built.transaction.as_ref().map(|t| t.len() as u64);
                let made = (built.instructions.clone(), bytes, built.compute_units);
                (Some(m.stamp.quote_id), Ok(made))
            }
            Err(refused) => (None, Err(refused.code)),
        };
        let (ctx, serialized) = (self.ctx.clone(), ask.serialize);
        let (head, micros) = (ctx.store.head(), took.as_micros());
        self.ctx.threads.task(async move {
            let build = BuildRecord {
                quote_id,
                serialized,
                made: made.map(|(instructions, bytes, compute_units)| Made {
                    bytes,
                    accounts: accounts_of(&instructions),
                    compute_units,
                }),
                head,
                micros: u64::try_from(micros).unwrap_or(u64::MAX),
            };
            for observer in &ctx.extras.observers {
                observer.built(&build);
            }
        });
    }

    /// [`Router::build`], told to no one: a pair whose route crosses a
    /// venue that does not serve the wallet, or that is not known to, is
    /// made once more without it.
    async fn making(&self, ask: &BuildAsk) -> Result<Building, Refused> {
        let until =
            Instant::now() + Duration::from_millis(u64::from(self.ctx.settings.request.build_ms));
        let first = match self.attempt(ask, None, until).await {
            Ok(made) => return Ok(made),
            Err(first) => first,
        };
        let (Plan::Pair(_), Some(without)) = (&ask.plan, first.without) else {
            return Err(first.refused);
        };
        // Held apart: a build's future is large, and few are made twice.
        match Box::pin(self.attempt(ask, Some(without), until)).await {
            Ok(made) => Ok(made),
            // A failure of the router's own, or a recipient the first try
            // could not read and this one found is no wallet.
            Err(again)
                if again.refused.code.status() >= 500
                    || again.refused.code == Code::BadRecipient =>
            {
                Err(again.refused)
            }
            Err(_) => Err(first.refused),
        }
    }

    /// One build of `ask` within `until`, a pair's quoted on its venues but
    /// `without`.
    async fn attempt(
        &self,
        ask: &BuildAsk,
        without: Option<VenueIx>,
        until: Instant,
    ) -> Result<Building, Unmade> {
        if let Err(refused) = self.serving() {
            if self.ctx.store.rent().is_err() {
                self.ctx
                    .tasks
                    .selfcheck
                    .rent_declined(self.ctx.store.head());
            }
            return Err(refused.into());
        }
        let chosen = self.chosen(ask, without, until).await?;
        flags::check(chosen.flags, ask.acknowledged)?;
        let failed = |fail: Fail| {
            let venues = self.wire_venues();
            let (mut refused, without) = match fail {
                Fail::Refused(refused) => return Unmade::from(refused),
                Fail::Declined(declined) => (
                    dad_api::build::declined(&declined, &venues),
                    unserved(&declined, &chosen.steps),
                ),
                Fail::Unread(venue) => (Refused::new(Code::TraderUnread, ""), Some(venue)),
            };
            if let Some(label) = without.and_then(|venue| venues.label(venue)) {
                refused.names().venue = Some(label.to_string());
            }
            Unmade { refused, without }
        };
        // From memory: the chain's price, and the blockhash where the
        // bytes are asked for.
        let (priority, source) = priority::resolve(&ask.priority, self.chain_price());
        let blockhash = if ask.serialize {
            self.blockhash()
        } else {
            None
        };
        let with = |facts: &dyn WalletFacts, read: &wallet::Read| {
            self.assemble(ask, &chosen, priority, blockhash, facts, read)
                .map_err(failed)
        };
        let none = wallet::Read::default();
        let another = (ask.recipient != ask.trader).then_some(ask.recipient);
        let needs = self.of_pools(&chosen.steps, |pool| pool.trader_needs(&ask.trader));
        let (built, reads) = if !ask.user_accounts.is_empty() {
            let (read, reads) =
                (self.read_alone(ask, &chosen.steps, &needs, until).await).map_err(failed)?;
            (with(&wallet::Said(&ask.user_accounts), &read)?, reads)
        } else if !self.ctx.settings.build.read_wallet {
            let (read, reads) =
                (self.read_alone(ask, &chosen.steps, &needs, until).await).map_err(failed)?;
            (with(&NoFacts, &read)?, reads)
        } else {
            // Built once with nothing known: what it asks about, and an
            // account a leg did not find, is what is read.
            let (first, keys) = {
                let asked = wallet::Asked::default();
                let first = self.assemble(ask, &chosen, priority, blockhash, &asked, &none);
                let mut keys = asked.keys();
                let stopped = match &first {
                    Err(Fail::Declined(Declined::Leg {
                        why: Decline::NotHeld(account),
                        ..
                    })) => {
                        keys.push(*account);
                        true
                    }
                    Err(Fail::Unread(_)) => true,
                    _ => false,
                };
                if stopped {
                    // The build stopped at a leg, before it asked
                    // about every account of the wallet: those of the
                    // route's mints are read in the same call.
                    for wallet in self.wallet_accounts(ask, &chosen.steps) {
                        if !keys.contains(&wallet) {
                            keys.push(wallet);
                        }
                    }
                } else if let Err(fail) = first {
                    return Err(failed(fail));
                }
                // The trader's own accounts the legs read (a venue's
                // account of the trader's volume), and those they must
                // know: read in the same call, so that a leg knows whether
                // each is there.
                let reads = self.of_pools(&chosen.steps, |pool| pool.trader_reads(&ask.trader));
                for key in reads.into_iter().chain(needs.iter().copied()) {
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
                // Another recipient's own account, and the fee's wallet,
                // to know each is a wallet: in the same call.
                for wallet in another.into_iter().chain(ask.fee_wallet) {
                    if !keys.contains(&wallet) {
                        keys.push(wallet);
                    }
                }
                (first, keys)
            };
            if keys.is_empty() {
                (first.map_err(failed)?, 0)
            } else {
                let read = self.read_once(&keys, &needs, until).await;
                self.pays_a_wallet(ask, &chosen.steps, read.as_ref())
                    .map_err(failed)?;
                if let (Some(read), Some(wallet)) = (&read, ask.fee_wallet) {
                    if read.0.get(&wallet).is_some_and(|held| {
                        held.as_ref().is_some_and(|account| !is_a_wallet(account))
                    }) {
                        return Err(failed(Fail::Declined(Declined::PlatformFee(
                            "feeAccount is a token account: name the wallet the fee is paid to",
                        ))));
                    }
                }
                match read {
                    Some(read) => (with(&read, &read)?, 1),
                    // No answer in time, or a read that failed: built
                    // again from what is held, as the first was, on the
                    // guard as it stands after the wait.
                    None => (with(&wallet::Asked::default(), &none)?, 1),
                }
            }
        };
        // A route that builds, and no blockhash to write its bytes on:
        // refused as today, after its declines.
        if ask.serialize && blockhash.is_none() {
            return Err(Refused::new(Code::BlockhashUnavailable, "").into());
        }
        // Kept to be joined to what lands with its instructions.
        self.ctx.tasks.selfcheck.authored(
            &built.instructions,
            &chosen.steps,
            chosen.routes.mode,
            chosen.routes.requested.is_some(),
            self.ctx.store.head(),
        );
        Ok(Building {
            built,
            routes: chosen.routes,
            stamp: BuildStamp {
                quote_id: chosen.quote_id.unwrap_or_else(|| self.ctx.calls.next_id()),
                last_valid_block_height: blockhash.map(|b| b.last_valid_block_height),
                priority_source: source,
                flags: chosen.flags,
            },
            reads,
            quoted: chosen.quoted,
        })
    }

    /// **The chosen routes built** for `ask`'s wallet with `facts`, a
    /// leg's accounts answered from `read` where it holds them: on the
    /// deploy, the clock and the rent the router holds now, each pool held
    /// for the time of the build.
    fn assemble(
        &self,
        ask: &BuildAsk,
        chosen: &Chosen,
        priority: dad_assembler::Priority,
        blockhash: Option<Blockhash>,
        facts: &dyn WalletFacts,
        read: &wallet::Read,
    ) -> Result<Built, Fail> {
        // The guard's verdicts in one load, the instructions made after
        // it: a venue held out now is not built through, whatever was
        // checked of it before this; and each program counted at the
        // length of its account in the same load.
        // Of a venue on this router's own proof of its build, a pool that
        // did not show it is not built through either.
        let guarded = self.guarded();
        let own = self.ctx.tasks.trial.own();
        for step in chosen.steps.iter().flat_map(|r| r.steps.iter()) {
            let served = (own.as_ref()).is_none_or(|own| own.serves(step.venue, &step.pool));
            if guarded.held.held_out.has(step.venue) || !served {
                let name = self
                    .ctx
                    .registry
                    .venues()
                    .get(usize::from(step.venue.0))
                    .map_or("", |v| v.info().name);
                return Err(Fail::Refused(Refused::new(Code::VenueUnverified, name)));
            }
        }
        if let Some(program) = self.token_held_in(&guarded, &chosen.steps) {
            return Err(Fail::Refused(Refused::new(
                Code::TokenProgramUnverified,
                program.to_string(),
            )));
        }
        let view = self.deploy();
        let deploy = view
            .builds()
            .map_err(|(code, why)| Refused::new(code, why))?;
        let clock = self
            .ctx
            .index
            .clock()
            .ok_or_else(|| Refused::new(Code::ClockMissing, ""))?;
        let rent = self.ctx.store.rent().map_err(|_| {
            self.ctx
                .tasks
                .selfcheck
                .rent_declined(self.ctx.store.head());
            Refused::new(Code::RentUnreadable, "")
        })?;
        let routes = &chosen.routes;
        // The request's fee, else the one the build's policy set and the
        // pair's quote priced.
        let fee = ask
            .fee(routes)
            .or(chosen.policy.map(|fee| dad_assembler::Fee {
                priced: Some(routes.amount_in),
                ..fee
            }));
        let pins = self.pins(&chosen.steps)?;
        // An account a leg must know is known by this build's read alone:
        // where that did not answer it, no leg is asked for.
        if let Some(venue) = unread(&chosen.steps, &pins, &ask.trader, read) {
            return Err(Fail::Unread(venue));
        }
        let request = Request {
            trader: ask.trader,
            recipient: ask.recipient,
            payer: ask.trader,
            mode: routes.mode,
            slippage_bps: ask.slippage_bps(routes),
            min_profit: routes.cycle_profit(),
            fee,
            tip: ask.tip,
            priority,
            wrap_sol: ask.wrap_sol,
            version: Version::V1,
            deploy,
            images: &guarded.images,
            blockhash: blockhash.map(|b| b.hash),
            wallet: facts,
            clock: &clock,
            rent,
        };
        let built = assemble(&chosen.steps, &pins, read, &request).map_err(Fail::Declined)?;
        // A split sent as one `JIT` group, where the settings let it.
        let jit = match self.ctx.settings.build.jit_routing {
            JitRouting::Off => JitRouting::Off,
            default => ask.jit_routing.unwrap_or(default),
        };
        if jit == JitRouting::Off {
            return Ok(built);
        }
        match view.sharing().and_then(|sharing| {
            folded(
                &built,
                &chosen.steps,
                &pins,
                read,
                &clock,
                sharing,
                self.ctx.settings.build.jit_bins,
            )
        }) {
            // The group's bytes where the split had them: a client that
            // asked for the transaction gets the folded one.
            Some(mut group) => {
                if built.transaction.is_some() {
                    group.transaction = dad_assembler::jit::transaction(&group, &request)
                        .map_err(Fail::Declined)?;
                }
                Ok(group)
            }
            None if jit == JitRouting::On => Err(Fail::Refused(Refused::bad(
                "jitRouting on: the route is not a split of one-step routes on pools the swap \
                 program prices",
            ))),
            None => Ok(built),
        }
    }

    /// **The accounts `named` of the pools of `routes`**
    /// ([`dad_venue::Pool::trader_reads`],
    /// [`dad_venue::Pool::trader_needs`]), each once.
    fn of_pools(
        &self,
        routes: &[Route],
        named: impl Fn(&dyn dad_venue::Pool) -> Vec<Address>,
    ) -> Vec<Address> {
        let mut out = Vec::new();
        let index = &*self.ctx.index;
        for step in routes.iter().flat_map(|r| r.steps.iter()) {
            let Some(pin) = index.pool(step.pool_id) else {
                continue;
            };
            for key in named(pin.held().pool) {
                if !out.contains(&key) {
                    out.push(key);
                }
            }
        }
        out
    }

    /// **The wallet's associated accounts of every mint `routes` move**,
    /// and the recipient's of what they pay, where it is another wallet:
    /// each under its mint's token program as the index holds it.
    fn wallet_accounts(&self, ask: &BuildAsk, routes: &[Route]) -> Vec<Address> {
        let index = &*self.ctx.index;
        let mut out = Vec::new();
        let mut account = |owner: &Address, mint: &Address| {
            let Some(at) = index.mint(mint) else {
                return;
            };
            let Ok(read) = index.mint_info(at).mint else {
                return;
            };
            if let Some(key) = dad_token::pda::ata(owner, &read.program, mint) {
                if !out.contains(&key) {
                    out.push(key);
                }
            }
        };
        for step in routes.iter().flat_map(|r| r.steps.iter()) {
            account(&ask.trader, &step.input);
            account(&ask.trader, &step.output);
        }
        if ask.recipient != ask.trader {
            if let Some(last) = routes.iter().filter_map(|r| r.steps.last()).next_back() {
                account(&ask.recipient, &last.output);
            }
        }
        out
    }

    /// **The routes a plan builds**, each step by the pool the router
    /// holds, and the flags they carry; a pair's on its venues but
    /// `without`.
    async fn chosen(
        &self,
        ask: &BuildAsk,
        without: Option<VenueIx>,
        until: Instant,
    ) -> Result<Chosen, Refused> {
        let venues = &self.wire_venues();
        match &ask.plan {
            Plan::Pair(_) => {
                let Some(mut pair) = ask.pair() else {
                    return Err(Refused::new(Code::Internal, "a pair with no ask"));
                };
                if let Some(venue) = without {
                    pair.ask.venues = pair.ask.venues.without(venue);
                }
                // A request that names no fee wallet takes the policy's fee,
                // priced into the quote as a fee it named would be.
                let (pair, policy) = match ask.fee_wallet {
                    None => self.with_policy(&pair),
                    Some(_) => (pair, None),
                };
                let facts = Facts {
                    fee: pair.fee,
                    tip: ask.tip.is_some(),
                    another_recipient: ask.recipient != ask.trader,
                    no_wrap: !ask.wrap_sol,
                };
                // Only a build from a pair needs the search's future.
                let quoted = Box::pin(self.requested(&pair, facts, Kind::Build)).await?;
                let found: &Answer = quoted
                    .answer
                    .as_ref()
                    .map_err(|none| dad_api::quote::refused(none, venues))?;
                let routes = plan::of_answer(found, &pair, venues)?;
                Ok(Chosen {
                    routes,
                    steps: found.routes.clone(),
                    flags: found.flags,
                    quote_id: Some(quoted.quote_id),
                    policy,
                    quoted: Some(Box::new(quoted)),
                })
            }
            Plan::Pinned(routes) => self.unquoted(routes, ask, Flags::NONE, None, until).await,
            Plan::Ticket(ticket) => {
                self.unquoted(&ticket.routes, ask, ticket.flags, ticket.measured, until)
                    .await
            }
        }
    }

    /// **A route this build did not quote** (a quote sent back; a ticket,
    /// whose flags `signed` it keeps), on the pools the router holds.
    /// Where a coin of the route's pair was not looked for in full, the
    /// build first waits for its read as the quote of a pair's build does,
    /// within `request.cold_ms` (`fetching` where the read did not land).
    /// The route is then priced again on the states held and held to the
    /// guard ([`judge`]), as a quote sent back always was: against the
    /// pair's price among the rest, so a route a pool read since beats
    /// past a limit is declined. The limits are the request's, but for a
    /// measure a ticket's signed flags say its quote was served over,
    /// which is held to the larger of the request's limit and what the
    /// ticket `measured` ([`signed_limits`]). Under the light profile a
    /// pool of the route whose state is behind the gate is read first,
    /// within `until` (`reread_gate` where it cannot be:
    /// [`crate::profile::reread_pools`]).
    async fn unquoted(
        &self,
        routes: &PinnedRoutes,
        ask: &BuildAsk,
        signed: Flags,
        measured: Option<Measured>,
        until: Instant,
    ) -> Result<Chosen, Refused> {
        let venues = &self.wire_venues();
        self.pinned_through(routes)
            .map_err(|(code, name)| Refused::new(code, name))?;
        let pair = Asked {
            ask: Ask {
                input: routes.input,
                output: routes.output,
                amount: routes.amount_in,
                mode: Mode::ExactIn,
                slippage_bps: 0,
                max_steps: PAIR_STEPS,
                venues: VenueSet::ALL,
                split: false,
                deposit: None,
                reserve_keys: 0,
                limits: ask.limits,
                work: self.ctx.settings.route.work,
                until: None,
                sample_deep: false,
            },
            facts: Facts::default(),
        };
        crate::tasks::cold::awaited(&self.ctx, &pair)
            .await
            .map_err(|none| dad_api::quote::refused(&none, venues))?;
        if self.ctx.tasks.profile.is_light() {
            let pools: Vec<_> = {
                let index = &*self.ctx.index;
                let _reading = Reading::new(index);
                let steps = held_steps(index, routes, venues)?;
                let steps = steps.iter().flat_map(|route| route.steps.iter());
                steps.map(|step| (step.pool_id, step.pool)).collect()
            };
            crate::profile::reread_pools(&self.ctx, &pools, until)
                .await
                .map_err(|why| dad_api::quote::refused(&why.into(), venues))?;
        }
        let limits = signed_limits(ask.limits, signed, measured);
        let (mut steps, judged) = found_and_judged(&*self.ctx.index, routes, venues, limits)?;
        self.mark_unverified(&mut steps);
        Ok(Chosen {
            routes: routes.clone(),
            steps,
            flags: signed.with(judged.flags),
            quote_id: None,
            policy: None,
            quoted: None,
        })
    }

    /// The pools of `routes`, each held for the whole build: 409
    /// `pool_missing` for one the index let go since it was found.
    fn pins(&self, routes: &[Route]) -> Result<BuildPins, Refused> {
        let index = &*self.ctx.index;
        let mut pins = Fixed::new();
        for step in routes.iter().flat_map(|r| r.steps.iter()) {
            let missing = || Refused::new(Code::PoolMissing, "").about(step.pool);
            let Some(pin) = index
                .pool(step.pool_id)
                .filter(|pin| pin.held().key == step.pool)
            else {
                return Err(missing());
            };
            pins.push(Some(pin.kept())).map_err(|_| missing())?;
        }
        Ok(pins)
    }

    /// **Another recipient of `ask` is a wallet**, as `read` found it, or
    /// nothing is built ([`recipient_is_a_wallet`]). Where the read did not
    /// answer it, nor an account a venue of `routes` must know, the build
    /// fails for that venue: a pair may be tried without it, and that try
    /// reads the recipient again.
    fn pays_a_wallet(
        &self,
        ask: &BuildAsk,
        routes: &[Route],
        read: Option<&wallet::Read>,
    ) -> Result<(), Fail> {
        if ask.recipient == ask.trader {
            return Ok(());
        }
        let Err(refused) = recipient_is_a_wallet(read, &ask.recipient) else {
            return Ok(());
        };
        if refused.code == Code::Rpc {
            let none = wallet::Read::default();
            let pins = self.pins(routes).unwrap_or_default();
            if let Some(venue) = unread(routes, &pins, &ask.trader, read.unwrap_or(&none)) {
                return Err(Fail::Unread(venue));
            }
        }
        Err(refused.into())
    }

    /// **Another recipient's account and those the legs must know**
    /// (`needs`), read alone in one call, where the build reads nothing
    /// else of the wallet (`userAccounts`, or `build.read_wallet` off):
    /// what it found of `needs`, and the calls it made, none where the
    /// trader is paid and nothing is needed.
    async fn read_alone(
        &self,
        ask: &BuildAsk,
        routes: &[Route],
        needs: &[Address],
        until: Instant,
    ) -> Result<(wallet::Read, u32), Fail> {
        let another = (ask.recipient != ask.trader).then_some(ask.recipient);
        let mut keys = needs.to_vec();
        keys.extend(another.filter(|key| !needs.contains(key)));
        if keys.is_empty() {
            return Ok((wallet::Read::default(), 0));
        }
        let read = self.read_once(&keys, needs, until).await;
        self.pays_a_wallet(ask, routes, read.as_ref())?;
        let mut read = read.unwrap_or_default();
        read.0.retain(|key, _| needs.contains(key));
        Ok((read, 1))
    }

    /// **`keys` read in one call** on the immediate lane, handed to the
    /// writer as any read, within `until`; `None` where it failed or came
    /// late. With `needs` among them, within half the time left, and one
    /// of those read more than [`NEED_BEHIND_MOST`] behind the head is
    /// left out, as one not answered.
    async fn read_once(
        &self,
        keys: &[Address],
        needs: &[Address],
        until: Instant,
    ) -> Option<wallet::Read> {
        let until = if needs.is_empty() {
            until
        } else {
            let now = Instant::now();
            now + until.saturating_duration_since(now) / 2
        };
        let head = self.ctx.store.head();
        let timer = self.ctx.threads.timer();
        let mut reading = self.ctx.reader.accounts(keys, Lane::Immediate);
        let reads = within(&mut reading, &timer, until).await?.ok()?;
        let mut read = wallet::Read::of(&reads);
        for old in reads
            .iter()
            .filter(|r| r.slot.saturating_add(NEED_BEHIND_MOST) < head)
        {
            if needs.contains(&old.key) {
                read.0.remove(&old.key);
            }
        }
        self.post_reads(reads);
        Some(read)
    }

    /// **The blockhash a build is made on now**: the newest the router
    /// holds, from the feed's block meta or the node, while
    /// [`BLOCKHASH_LEAST_LEFT`] blocks of its life are left, counted by the
    /// head and by the time since it was taken ([`BLOCKHASH_MOST_AGE`] at
    /// most); none otherwise. Never a call to the node.
    pub fn blockhash(&self) -> Option<Blockhash> {
        self.ctx
            .tasks
            .fresh
            .blockhash(self.ctx.store.head(), self.ctx.times.blockhash_most_age)
    }

    /// **The chain's price a compute unit** a build that delegates its
    /// priority fee is made with now: the last read while
    /// [`PRICE_MOST_AGE`] old at most, else the floor. Never a call to the
    /// node.
    pub fn chain_price(&self) -> Price {
        self.ctx.tasks.fresh.price()
    }
}

/// **The venue of `routes` that does not serve the wallet**, where that is
/// why they were `declined`.
fn unserved(declined: &Declined, routes: &[Route]) -> Option<VenueIx> {
    let Declined::Leg {
        route,
        step,
        why: Decline::Trader(_),
    } = declined
    else {
        return None;
    };
    let route = routes.get(usize::from(*route))?;
    route.steps.get(usize::from(*step)).map(|step| step.venue)
}

/// **The first venue of `routes` that must know an account of `trader`'s
/// `read` does not answer** ([`dad_venue::Pool::trader_needs`]), its pool
/// one of `pins`.
fn unread(
    routes: &[Route],
    pins: &[Option<dad_index::IndexPin>],
    trader: &Address,
    read: &wallet::Read,
) -> Option<VenueIx> {
    let steps = routes.iter().flat_map(|r| r.steps.iter());
    let mut pinned = steps.zip(pins.iter().flatten());
    pinned.find_map(|(step, pin)| {
        let needs = pin.held().pool.trader_needs(trader);
        let known = needs.iter().all(|key| read.0.contains_key(key));
        (!known).then_some(step.venue)
    })
}

/// The length of a token program's multisig: a wallet of its own, which
/// signs for the accounts it owns.
const MULTISIG_LEN: usize = 355;

/// **Whether another recipient, as `read` found it, is a wallet**: an
/// account of a token program that is not a multisig (a token account, a
/// mint) is not, 400 `bad_recipient`: the output would land in an
/// associated account it owns, out of the wallet's reach. Nothing read (the
/// call failed or came late), 503 `rpc`: never paid blind. Not on chain,
/// or of any other program, it is.
fn recipient_is_a_wallet(read: Option<&wallet::Read>, recipient: &Address) -> Result<(), Refused> {
    match read.and_then(|read| read.0.get(recipient)) {
        None => Err(Refused::new(Code::Rpc, "")),
        Some(Some(account)) if !is_a_wallet(account) => Err(dad_api::build::bad_recipient()),
        Some(_) => Ok(()),
    }
}

/// The accounts `instructions` name, programs too, each once.
fn accounts_of(instructions: &[dad_venue::Instruction]) -> u64 {
    let mut named: Vec<Address> = instructions
        .iter()
        .flat_map(|ix| ix.accounts.iter().map(|a| a.pubkey).chain([ix.program_id]))
        .collect();
    named.sort_unstable();
    named.dedup();
    named.len() as u64
}

/// **Whether an account on chain can be a wallet**: not one of a token
/// program, but its multisig.
fn is_a_wallet(account: &dad_venue::Account) -> bool {
    use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
    !(account.owner == TOKEN_PROGRAM || account.owner == TOKEN_2022_PROGRAM)
        || account.data.len() == MULTISIG_LEN
}

/// **The routes built**, on the pools `pins` hold, a leg's accounts
/// answered from `read` where it holds them, for `req`.
pub(crate) fn assemble(
    routes: &[Route],
    pins: &[Option<dad_index::IndexPin>],
    read: &wallet::Read,
    req: &Request<'_>,
) -> Result<Built, Declined> {
    let mut held = pins.iter().flatten().map(Pinned::held);
    let overs: [_; dad_assembler::STEPS_ALL] = std::array::from_fn(|_| {
        let h = held.next()?;
        Some((
            h.pool,
            Over {
                read,
                held: h.accounts,
            },
        ))
    });
    let mut overs = overs.iter().flatten();
    Planned::with_routes(
        routes,
        || {
            overs
                .next()
                .map(|(pool, over)| (*pool, over as &dyn Accounts))
        },
        |planned| {
            crate::addresses::with(|scratch| {
                let mut scratch = scratch.borrow_mut();
                let scratch: &mut BuildScratch = &mut scratch;
                dad_assembler::build(planned, req, scratch)
            })
        },
    )
}

/// **`built`, a split of one-step routes, as one `JIT` group**
/// ([`dad_assembler::jit::fold`]): each route's pool read where the build
/// read it, every candidate allowed a share. `None` where the routes are
/// not that, a pool does not answer [`dad_venue::Pool::jit`], or the group
/// does not fold.
fn folded(
    built: &Built,
    routes: &[Route],
    pins: &[Option<dad_index::IndexPin>],
    read: &wallet::Read,
    clock: &dad_venue::Clock,
    sharing: dad_assembler::jit::Sharing,
    bins: bool,
) -> Option<Built> {
    if built.swaps.len() < 2 || built.swaps.len() != routes.len() {
        return None;
    }
    let mut reads = Vec::with_capacity(routes.len());
    let mut overs = Vec::with_capacity(routes.len());
    for (route, pin) in routes.iter().zip(pins) {
        let [step] = &route.steps[..] else {
            return None;
        };
        let held = pin.as_ref()?.held();
        let over = Over {
            read,
            held: held.accounts,
        };
        let mut jit = held.pool.jit(&step.input, &over, clock)?;
        // The bins' kernel only where the settings let it, and only on
        // a build that has it.
        if jit.bins.is_some() && (!bins || sharing == dad_assembler::jit::Sharing::Quarters) {
            return None;
        }
        // The build with quarters reads no walk across ticks.
        if sharing == dad_assembler::jit::Sharing::Quarters {
            if let Some(cl) = &mut jit.cl {
                cl.crossings.clear();
            }
        }
        reads.push(jit);
        overs.push(over);
    }
    let legs = u8::try_from(routes.len()).ok()?;
    // A build that shares by sixteenths weighs the split's own shares too,
    // and runs them where they pay as much (SPEC §4.6.1).
    let legs = if sharing == dad_assembler::jit::Sharing::Sixteenths {
        legs | dad_wire::consts::JIT_SPLIT_SHARES
    } else {
        legs
    };
    let group = dad_assembler::jit::fold(built, &reads, legs, None).ok()?;
    // The program prices the group again when it runs, and shares the
    // input its own way (the best candidate alone, or the best two at
    // quarters): a group it would price under the split's quote, at the
    // state the quote was made on, is not sent. A share a candidate's
    // kernel cannot take (a turn that crosses a tick) is priced at nothing.
    let data = |key: &Address| {
        overs.iter().find_map(|over| match over.get(key) {
            dad_venue::Held::Present(account) => Some(account.data),
            _ => None,
        })
    };
    let first = &routes.first()?.steps[0];
    let cost_out =
        dad_assembler::jit::compute_cost_out(&group, built, &first.input, &first.output)?;
    dad_assembler::jit::worth_folding(
        &group,
        &data,
        sharing,
        clock.unix_timestamp,
        built.amount_out,
        cost_out,
    )
    .then_some(group)
}

/// **A pinned plan's routes found on the pools `market` holds and judged
/// on them, in one ask** ([`Reading`]): it begins before the first number
/// is read of the market (a mint's, a pool's of its pair) and ends after
/// the judging, so that no number found is given to another pool before
/// the judging reads it. The judging's own ask ([`judge`]) covers its
/// pricing alone.
fn found_and_judged<M: Market>(
    market: &M,
    plan: &PinnedRoutes,
    venues: &Venues<'_>,
    limits: Limits,
) -> Result<(Routes, Judged), Refused> {
    let _reading = Reading::new(market);
    let steps = held_steps(market, plan, venues)?;
    let judged =
        judge(market, &steps, limits, &mut Scratch::new()).map_err(|why| unjudged(why, venues))?;
    Ok((steps, judged))
}

/// **A pinned plan's routes on the pools `market` holds**: each step at
/// the amounts it was sent with, its pool found among the pools of its
/// pair by its address, else 409 `pool_missing`. Each leg walks as the
/// search walked it: a route alone by its steps ([`walk`]), and every leg
/// of a split [`ROUTE_WALK`], since the split's legs share the
/// transaction's keys as a route's do, and its look held them to that.
/// A split's single steps walked as routes alone name more arrays than its
/// look counted, past what a message carries (`wire_limit`).
fn held_steps<M: Market>(
    market: &M,
    plan: &PinnedRoutes,
    venues: &Venues<'_>,
) -> Result<Routes, Refused> {
    let mut edges = Edges::new();
    let mut out = Routes::new();
    let split = plan.routes.len() > 1;
    for route in &plan.routes {
        let mut steps = Fixed::new();
        let walk = if split {
            ROUTE_WALK
        } else {
            walk(route.steps.len())
        };
        for pinned in &route.steps {
            let missing = || Refused::new(Code::PoolMissing, "").about(pinned.pool);
            let (Some(a), Some(b)) = (market.mint(&pinned.input), market.mint(&pinned.output))
            else {
                return Err(missing());
            };
            edges.clear();
            market.pair(a, b, &mut edges);
            let found = edges.iter().find_map(|edge| {
                let pin = market.pool(edge.pool)?;
                let held = pin.held();
                (held.key == pinned.pool).then_some((edge.pool, held.venue, held.state_slot))
            });
            let Some((pool_id, venue, state_slot)) = found else {
                return Err(missing());
            };
            if venues.info(venue).map(|i| i.id) != Some(pinned.venue) {
                return Err(missing());
            }
            let _ = steps.push(Step {
                pool: pinned.pool,
                pool_id,
                venue,
                input: pinned.input,
                output: pinned.output,
                amount_in: pinned.amount_in,
                amount_out: pinned.amount_out,
                walk,
                walk_steps: pinned.walk_steps,
                state_slot,
                ..Step::default()
            });
        }
        let _ = out.push(Route {
            steps,
            share_bps: route.share_bps,
        });
    }
    Ok(out)
}

/// **The limits a route a build did not quote is held to**: `limits`, the
/// request's, but for a measure the route's `signed` flags (a ticket's)
/// say its quote was served over, which its client raised then and
/// acknowledges now: the larger of the request's limit and what the
/// ticket `measured` on it when it was served. A flag lifts a limit to
/// what was signed, never further: a route that measures worse on the
/// states held now than it did when quoted, and worse than the request
/// accepts, is declined. A quote sent back carries no signed flag.
fn signed_limits(limits: Limits, signed: Flags, measured: Option<Measured>) -> Limits {
    let raised = |flag: Flags, limit: u16, at: Option<u16>| match at {
        Some(bps) if signed.has(flag) => limit.max(bps),
        _ => limit,
    };
    Limits {
        fee_bps: raised(
            Flags::FEE_OVER_LIMIT,
            limits.fee_bps,
            measured.map(|m| m.fee_bps),
        ),
        impact_bps: raised(
            Flags::IMPACT_OVER_LIMIT,
            limits.impact_bps,
            measured.and_then(|m| m.impact).map(|impact| impact.bps),
        ),
        unknown_impact: limits.unknown_impact || signed.has(Flags::IMPACT_UNKNOWN),
    }
}

/// A pinned trade the guard did not let pass, as the wire says it.
pub(crate) fn unjudged(why: Unjudged, venues: &Venues<'_>) -> Refused {
    match why {
        Unjudged::Declined(declined, route) => {
            dad_api::quote::refused(&NoAnswer::Declined(declined, *route), venues)
        }
        Unjudged::Refused(pool) => dad_api::quote::refused(&NoAnswer::Refused(pool), venues),
        Unjudged::Missing(key) => Refused::new(Code::PoolMissing, "").about(key),
        Unjudged::NoClock => Refused::new(Code::ClockMissing, ""),
        Unjudged::NotARoute => Refused::bad("routePlan: not a route this router builds"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::{Cell, RefCell};
    use std::sync::Arc;

    use dad_search::market::memory::{MemoryMarket, MemoryPin};
    use dad_search::market::{Looked, MintId, MintInfo, PoolId, TOP};
    use dad_testkit::accounts::{address, Chain};
    use dad_testkit::vaults::VaultsSpec;
    use dad_testkit::{CLOCK, KIT_VAULTS};
    use dad_venue::{Registry, Venue};

    /// **Today's floor and ceiling**: nothing read is the floor, 10,000
    /// micro-lamports a unit, said `floor`; a price over 1,000,000 is the
    /// ceiling; one between them is the chain's.
    #[test]
    fn the_chain_price_is_held_to_todays_floor_and_ceiling() {
        assert_eq!(
            (chain_price(None).micro_lamports, chain_price(None).source),
            (10_000, Source::Floor)
        );
        assert_eq!(chain_price(Some(0)).micro_lamports, 10_000);
        assert_eq!(chain_price(Some(10_000)).source, Source::Floor);
        assert_eq!(
            (
                chain_price(Some(25_000)).micro_lamports,
                chain_price(Some(25_000)).source
            ),
            (25_000, Source::Chain)
        );
        assert_eq!(
            (
                chain_price(Some(5_000_000)).micro_lamports,
                chain_price(Some(5_000_000)).source
            ),
            (1_000_000, Source::Ceiling)
        );
    }

    /// A market that tells, at each number read of it, how many asks are
    /// open on it.
    struct Watched<'m> {
        inner: &'m MemoryMarket,
        open: Cell<u32>,
        reads: RefCell<Vec<(&'static str, u32)>>,
    }

    impl Watched<'_> {
        fn read(&self, what: &'static str) {
            self.reads.borrow_mut().push((what, self.open.get()));
        }
    }

    impl Market for Watched<'_> {
        type Pin<'p>
            = MemoryPin<'p>
        where
            Self: 'p;

        fn mint(&self, key: &Address) -> Option<MintId> {
            self.read("mint");
            self.inner.mint(key)
        }
        fn mint_info(&self, mint: MintId) -> MintInfo {
            self.inner.mint_info(mint)
        }
        fn edges(&self, mint: MintId, out: &mut Edges) -> usize {
            self.read("edges");
            self.inner.edges(mint, out)
        }
        fn pair(&self, a: MintId, b: MintId, out: &mut Edges) -> usize {
            self.read("pair");
            self.inner.pair(a, b, out)
        }
        fn top(
            &self,
            a: MintId,
            b: MintId,
            input: MintId,
            band: u8,
            out: &mut [PoolId; TOP],
        ) -> usize {
            self.read("top");
            self.inner.top(a, b, input, band, out)
        }
        fn near(&self, mint: MintId, out: &mut [MintId]) -> usize {
            self.inner.near(mint, out)
        }
        fn depth(&self, pool: PoolId, mint: MintId) -> u64 {
            self.inner.depth(pool, mint)
        }
        fn degree(&self, mint: MintId) -> usize {
            self.inner.degree(mint)
        }
        fn hubs(&self) -> &[MintId] {
            self.inner.hubs()
        }
        fn pool(&self, at: PoolId) -> Option<MemoryPin<'_>> {
            self.read("pool");
            self.inner.pool(at)
        }
        fn looked(&self, mint: &Address) -> Looked {
            self.inner.looked(mint)
        }
        fn stopped(&self, a: MintId, b: MintId) -> Option<MemoryPin<'_>> {
            self.inner.stopped(a, b)
        }
        fn migrating(&self, mint: MintId) -> bool {
            self.inner.migrating(mint)
        }
        fn epoch(&self, mint: MintId) -> u32 {
            self.inner.epoch(mint)
        }
        fn clock(&self) -> Option<dad_venue::Clock> {
            self.inner.clock()
        }
        fn head(&self) -> u64 {
            self.inner.head()
        }
        fn used(&self, pool: PoolId) {
            self.inner.used(pool);
        }
        fn read_begin(&self) -> u64 {
            self.open.set(self.open.get() + 1);
            self.inner.read_begin()
        }
        fn read_done(&self, begun: u64) {
            self.open.set(self.open.get() - 1);
            self.inner.read_done(begun);
        }
    }

    /// **A pinned plan is found and judged in one ask, begun before its
    /// first number is read.** A market of one pool of a coin and a hub;
    /// the route quoted on it, sent back as a pinned plan, is found and
    /// judged. Every number read of the market (the mints, the pair's
    /// pools, the pool pinned) is read inside an ask; while the judging
    /// pins the pool, two are open: the build's and the judging's own
    /// (red: the build's ask begun after the pools were found, the mints
    /// and the pair read with none open; the build saying no ask).
    #[test]
    fn a_pinned_plan_is_found_and_judged_in_one_ask_begun_before_its_numbers() {
        let (coin, hub) = (address("pinned coin"), address("pinned hub"));
        let pool = address("pinned pool");
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool, coin, hub, [1_000 * 1_000_000_000; 2]);
        spec.put(&mut chain);
        let registry = Registry::new([&KIT_VAULTS as &'static dyn Venue]).expect("the venue");
        let mut market = MemoryMarket::new(&registry, Arc::new(chain));
        market.set_clock(Some(CLOCK));
        market.set_head(100);
        market.open(spec.candidate()).expect("a made-up pool opens");
        market.set_hubs(&[hub]);
        let ask = Ask {
            input: coin,
            output: hub,
            amount: 1_000_000,
            mode: Mode::ExactIn,
            slippage_bps: 50,
            max_steps: 1,
            venues: VenueSet::ALL,
            split: false,
            deposit: None,
            reserve_keys: 0,
            limits: Limits::NONE,
            work: 1_024,
            until: None,
            sample_deep: false,
        };
        let answer = dad_search::route::quote(&market, &AnyShape, &ask, None, &mut Scratch::new())
            .expect("served");
        let step = &answer.routes[0].steps[0];
        assert_eq!(step.pool, pool);
        let plan = PinnedRoutes {
            input: coin,
            output: hub,
            mode: Mode::ExactIn,
            amount_in: answer.amount_in,
            amount_out: answer.amount_out,
            slippage_bps: 50,
            min_profit: None,
            routes: vec![dad_api::PinnedRoute {
                steps: vec![dad_api::PinnedStep {
                    pool,
                    venue: KIT_VAULTS.info().id,
                    input: coin,
                    output: hub,
                    amount_in: step.amount_in,
                    amount_out: step.amount_out,
                    walk_steps: None,
                }],
                share_bps: 10_000,
            }],
            fee: None,
            requested: None,
            quote_id: None,
        };
        let infos = [KIT_VAULTS.info()];
        let venues = Venues::new(&infos, &dad_api::English);
        let watched = Watched {
            inner: &market,
            open: Cell::new(0),
            reads: RefCell::new(Vec::new()),
        };
        let (steps, _) =
            found_and_judged(&watched, &plan, &venues, Limits::NONE).expect("found and judged");
        assert_eq!(steps[0].steps[0].pool, pool);
        assert_eq!(watched.open.get(), 0, "every ask ended");
        let reads = watched.reads.borrow();
        for what in ["mint", "pair", "pool"] {
            assert!(
                reads.iter().any(|r| r.0 == what),
                "no {what} read: {reads:?}"
            );
        }
        assert!(
            reads.iter().all(|r| r.1 >= 1),
            "a number read with no ask open: {reads:?}"
        );
        assert!(
            reads.iter().any(|r| r.0 == "pool" && r.1 == 2),
            "the judging's pin inside the build's ask: {reads:?}"
        );
    }

    /// **A split's legs walk as its look walked them.** A plan of one
    /// route of one step walks twenty arrays; the same step as one of two
    /// routes of a split walks twelve, as the search held it (red: twenty
    /// for every route of one step, and a split whose look fit past what
    /// a message carries once built).
    #[test]
    fn a_split_walks_its_legs_as_its_look_did() {
        let (coin, hub) = (address("split coin"), address("split hub"));
        let pool = address("split pool");
        let mut chain = Chain::new();
        let spec = VaultsSpec::new(pool, coin, hub, [1_000 * 1_000_000_000; 2]);
        spec.put(&mut chain);
        let registry = Registry::new([&KIT_VAULTS as &'static dyn Venue]).expect("the venue");
        let mut market = MemoryMarket::new(&registry, Arc::new(chain));
        market.set_clock(Some(CLOCK));
        market.set_head(100);
        market.open(spec.candidate()).expect("a made-up pool opens");
        let route = |share_bps| dad_api::PinnedRoute {
            steps: vec![dad_api::PinnedStep {
                pool,
                venue: KIT_VAULTS.info().id,
                input: coin,
                output: hub,
                amount_in: 1_000_000,
                amount_out: 1,
                walk_steps: None,
            }],
            share_bps,
        };
        let plan = |routes| PinnedRoutes {
            input: coin,
            output: hub,
            mode: Mode::ExactIn,
            amount_in: 1_000_000,
            amount_out: 1,
            slippage_bps: 50,
            min_profit: None,
            routes,
            fee: None,
            requested: None,
            quote_id: None,
        };
        let infos = [KIT_VAULTS.info()];
        let venues = Venues::new(&infos, &dad_api::English);
        let alone = held_steps(&market, &plan(vec![route(10_000)]), &venues).expect("found");
        assert_eq!(alone[0].steps[0].walk, walk(1));
        let split =
            held_steps(&market, &plan(vec![route(5_000), route(5_000)]), &venues).expect("found");
        for r in split.iter() {
            assert_eq!(r.steps[0].walk, ROUTE_WALK);
        }
        assert_ne!(walk(1), ROUTE_WALK);
    }

    /// A build that takes every route.
    struct AnyShape;

    impl dad_search::route::Buildable for AnyShape {
        fn shape(
            &self,
            _routes: &[Route],
            _ask: &Ask,
        ) -> Result<dad_search::route::Shape, &'static str> {
            Ok(dad_search::route::Shape {
                keys: 20,
                compute_units: 100_000,
                loaded_bytes: 10_000,
                wire_bytes: 600,
                spend: None,
            })
        }
    }
}
