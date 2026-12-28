//! What the assembler is asked and what it answers.

use std::fmt;

use dad_search::route::{Fixed, Route, Step};
use dad_tx::budget::Source;
use dad_tx::cost::RentCost;
use dad_tx::wire::{Config, Version};

use dad_token::pda::Atas;
use dad_venue::{Accounts, Address, Clock, Decline, Instruction, Mode, Pool, VenueId};

pub use dad_search::route::Shape;

/// **One step of a route to build**: the pool as the search priced it,
/// pinned for the whole build, what its leg reads besides the pool, and
/// the step's amounts.
#[derive(Clone, Copy)]
pub struct PlannedStep<'a> {
    pub pool: &'a dyn Pool,
    pub accounts: &'a dyn Accounts,
    pub step: &'a Step,
}

/// **The most routes one transaction carries**: one, or a split of up to
/// this many, each its own `swap` instruction.
pub const ROUTES: usize = dad_search::route::ROUTES_MOST;

/// **The most steps one transaction carries over all its routes**: two
/// routes of [`crate::MAX_STEPS`], or more routes of fewer; a transaction's
/// keys hold no more.
pub const STEPS_ALL: usize = 2 * crate::MAX_STEPS;

/// **A route to build**: its steps in order, and the share of the input it
/// takes, 10,000 alone and less in a split. A build takes one route, or
/// the routes of a split, at most [`ROUTES`].
#[derive(Clone, Copy, Default)]
pub struct Planned<'a> {
    pub steps: &'a [PlannedStep<'a>],
    pub share_bps: u16,
}

impl Planned<'_> {
    /// Lend the plans of up to [`ROUTES`] searched routes without
    /// allocating.
    /// `held` supplies the pool and accounts of each step in route order.
    pub fn with_routes<'a, T>(
        routes: &'a [Route],
        mut held: impl FnMut() -> Option<(&'a dyn Pool, &'a dyn Accounts)>,
        use_plans: impl FnOnce(&[Planned<'_>]) -> Result<T, Declined>,
    ) -> Result<T, Declined> {
        let mut plans = [Planned::default(); ROUTES];
        if routes.len() > plans.len() {
            return Err(Declined::Unbuildable(
                "more than four routes in one transaction",
            ));
        }
        if routes.iter().map(|route| route.steps.len()).sum::<usize>() > STEPS_ALL {
            return Err(Declined::Unbuildable(
                "more steps than one transaction carries",
            ));
        }
        // The first step fills the unused places; only the written
        // prefix is lent. Each searched route holds at most MAX_STEPS.
        let mut steps = None;
        for (at, step) in routes
            .iter()
            .flat_map(|route| route.steps.iter())
            .enumerate()
        {
            let (pool, accounts) = held().ok_or(Declined::PoolMissing(step.pool))?;
            let planned = PlannedStep {
                pool,
                accounts,
                step,
            };
            #[allow(
                clippy::unnecessary_lazy_evaluations,
                reason = "fill the scratch array once, not for every step"
            )]
            let slots = steps.get_or_insert_with(|| [planned; STEPS_ALL]);
            slots[at] = planned;
        }
        let mut steps = steps.as_ref().map_or(&[][..], |s| &s[..]);
        for (plan, route) in plans.iter_mut().zip(routes) {
            let (take, rest) = steps.split_at(route.steps.len());
            *plan = Planned {
                steps: take,
                share_bps: route.share_bps,
            };
            steps = rest;
        }
        use_plans(&plans[..routes.len()])
    }
}

/// **The integrator's fee**: what the `swap` program takes of the trade
/// for the integrator's wallet, in basis points, on one side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fee {
    /// The wallet the fee is paid to: its token account of the mint of
    /// the side the fee is taken on receives it.
    pub wallet: Address,
    pub bps: u16,
    /// Taken from what the wallet gives (`true`) or from what it receives.
    pub on_input: bool,
    /// **The input the quote served with the fee in it**, where the quote
    /// priced the fee: what the wallet gives, the fee included. The build
    /// delivers those numbers and no other, and declines a route whose
    /// steps do not add up to them. `None`: a fee asked only at the build:
    /// the wallet gives the first step's input as quoted, the program
    /// takes the fee out of it, the first step swaps the rest, and the
    /// floor makes room for the fee.
    ///
    /// A number and not a switch: on the input side several deposits leave
    /// the first step the same input once the fee is taken (the fee is
    /// rounded down), and the wallet gives the one it asked to give.
    pub priced: Option<u64>,
}

/// **A tip**: lamports the payer sends to a wallet, first in the
/// transaction. There is none unless the request names one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tip {
    pub to: Address,
    pub lamports: u64,
}

/// **The priority fee the transaction declares**, already resolved from
/// what the client wrote and what the chain asks: the assembler reads no
/// market.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Priority {
    /// None: the transaction declares no priority fee.
    #[default]
    None,
    /// A total in lamports, as the client wrote it.
    Total(u64),
    /// A price a compute unit, in micro-lamports, on the limit the build
    /// declares, and the most it may come to in lamports.
    PerUnit { micro_lamports: u64, most: u64 },
}

/// **The `swap` program's deploy**: the program, its config account as
/// it is held, and the length its program data loads at. A route's
/// steps go only to venues this config has a live row for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deploy {
    pub program: Address,
    pub config: Address,
    /// The config account's bytes, its rows among them.
    pub config_data: Vec<u8>,
    /// The bytes the program's data loads at, as held.
    pub program_bytes: u32,
}

/// **What is known of one of the wallet's accounts**, from this request
/// alone: what the client said of it, or what was read for it. Nothing is
/// remembered from one request to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    /// It is on chain: an idempotent create costs nothing, and a close
    /// returns rent this transaction did not pay.
    Exists,
    /// It is not on chain, read or said in this request: the build may
    /// create it and close it again.
    Absent,
    /// A wallet with these lamports and no account data.
    Lamports(u64),
    /// Not known: created idempotently, never closed, its creation
    /// declared at the most it costs, the rent not exact.
    NotKnown,
}

/// **What a build knows of the wallet's accounts.**
pub trait WalletFacts {
    fn fact(&self, account: &Address) -> Fact;
}

/// Nothing is known of any account: every one is [`Fact::NotKnown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NoFacts;

impl WalletFacts for NoFacts {
    fn fact(&self, _account: &Address) -> Fact {
        Fact::NotKnown
    }
}

/// **What a build is asked**, besides its routes.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    /// Whose accounts the legs spend from. The trader signs.
    pub trader: Address,
    /// Who receives the output: the trader, or another wallet.
    pub recipient: Address,
    /// Who pays the transaction and the rent of what it creates.
    pub payer: Address,
    pub mode: Mode,
    pub slippage_bps: u32,
    /// Enforce this profit in atoms on an exact-in cycle, even at zero.
    pub min_profit: Option<u64>,
    pub fee: Option<Fee>,
    pub tip: Option<Tip>,
    pub priority: Priority,
    /// Native SOL is wrapped before the route and unwrapped after it.
    pub wrap_sol: bool,
    pub version: Version,
    pub deploy: &'a Deploy,
    /// **The length of the account each program's code is in, as the
    /// caller read it for the build the program runs**: a program counts
    /// in the bytes the transaction loads at the larger of this and the
    /// image its module, or `dad-tx`, declares. A program redeployed in a
    /// longer account loads all of it. Empty where nothing was read.
    pub images: &'a [(Address, u32)],
    /// With one, the answer carries the transaction's bytes too.
    pub blockhash: Option<[u8; 32]>,
    pub wallet: &'a dyn WalletFacts,
    pub clock: &'a Clock,
    /// Lamports of rent a byte of an account, as the chain says it.
    pub rent: u64,
}

/// **What a route's cost is asked with**: what a [`Request`] says that
/// changes the transaction's size and budget, before a wallet is known,
/// and the clock its legs are built at.
#[derive(Debug, Clone, Copy)]
pub struct ShapeRequest<'a> {
    pub mode: Mode,
    pub slippage_bps: u32,
    pub fee: Option<Fee>,
    /// A tip is asked for.
    pub tip: bool,
    /// The output goes to a wallet other than the trader's.
    pub another_recipient: bool,
    pub wrap_sol: bool,
    pub version: Version,
    pub deploy: &'a Deploy,
    /// Keys the client keeps for accounts of its own.
    pub reserve_keys: u8,
    /// The clock a leg is built at: a venue's leg may read it, as its
    /// quote does.
    pub clock: &'a Clock,
}

/// **A build's buffers**: what it keeps between builds, so that it
/// allocates and derives less once they have grown. A thread keeps one
/// and hands it to every build it runs. Nothing in it is an answer: the
/// addresses it remembers are what a derivation gives, and a build with a
/// new one is the same build.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct BuildScratch {
    /// The message compiled, in buffers kept.
    pub(crate) compiler: dad_tx::message::Compiler,
    /// The associated token accounts derived.
    pub(crate) addresses: Atas,
    /// What a count of the message keeps.
    pub(crate) buffers: crate::budget::Buffers,
}

impl BuildScratch {
    pub fn new() -> BuildScratch {
        BuildScratch::default()
    }
}

/// How a route is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Form {
    /// Through the `swap` program.
    Route,
    /// A single step as its venue's own instruction, for a venue the
    /// deploy's config has no live row for.
    Direct,
}

/// **The shape of a built transaction**, the word an answer says it with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuildShape {
    /// Every leg is fed its input; an exact-out route built this way is
    /// fed the most the wallet accepted and spends it.
    TokenExactIn,
    /// The same, with native SOL on a side of the route.
    NativeExactIn,
    /// The first leg is its venue's instruction that pins its output.
    ExactOut,
    /// Several routes in one transaction, each fed its share.
    TokenExactInSplit,
}

impl BuildShape {
    /// The words, in the order of the variants.
    pub const LABELS: [&'static str; 4] = [
        "token_exact_in",
        "native_exact_in",
        "exact_out",
        "token_exact_in_split",
    ];

    pub const fn label(self) -> &'static str {
        match self {
            BuildShape::TokenExactIn => BuildShape::LABELS[0],
            BuildShape::NativeExactIn => BuildShape::LABELS[1],
            BuildShape::ExactOut => BuildShape::LABELS[2],
            BuildShape::TokenExactInSplit => BuildShape::LABELS[3],
        }
    }
}

/// **A route, built.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    /// Every instruction of the transaction, in the order it runs.
    pub instructions: Vec<Instruction>,
    /// Where the swaps are among them: the `swap` program's instruction of
    /// each route, or the venue's own on a step sent alone.
    pub swaps: Fixed<u16, ROUTES>,
    pub form: Form,
    pub shape: BuildShape,
    /// What the wallet gives and receives, as the route was priced.
    pub amount_in: u64,
    pub amount_out: u64,
    /// The least the transaction delivers, and the most it takes.
    pub min_return: u64,
    pub max_amount_in: u64,
    /// The transaction spends its most, whatever the route's input:
    /// exact-out, fed the cap.
    pub spends_threshold: bool,
    pub compute_units: u32,
    pub compute_source: Source,
    pub loaded_bytes: u32,
    /// The header of a version 1 message: the budget it declares.
    pub config: Config,
    /// The priority fee in lamports, and the price a unit it comes from
    /// (0 where the client wrote a total).
    pub priority_lamports: u64,
    pub priority_micro_lamports: u64,
    pub tip_lamports: u64,
    pub base_fee: u64,
    pub rent: RentCost,
    /// The unsigned transaction, where a blockhash was given.
    pub transaction: Option<Vec<u8>>,
}

/// The least output that pays a cycle's profit, or no such output at this quote.
pub fn cycle_floor(input: u64, output: u64, profit: u64) -> Option<u64> {
    input.checked_add(profit).filter(|&floor| output >= floor)
}

/// **Why a route is not built.** A closed list, each with its label
/// ([`Declined::label`]); a leg's own decline keeps its module's word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Declined {
    /// A leg's module did not build it: the route, the step, and why.
    Leg { route: u8, step: u8, why: Decline },
    /// The pool of a step is not held.
    PoolMissing(Address),
    /// The token program of this mint is not known.
    TokenProgram(Address),
    /// The two routes of a split write this account, which one route's
    /// quote did not see the other move.
    SharedAccount(Address),
    /// Past what a message carries: keys, instructions or bytes.
    WireLimit,
    /// The route does not go on the wire as it is.
    Wire(&'static str),
    /// More steps than the `swap` program runs in a route.
    ProgramHopLimit,
    /// The transfers of this mint are stopped.
    TransferGuard(Address),
    /// The integrator's fee does not fit the route as priced.
    PlatformFee(&'static str),
    /// The compute the route declares is past what a transaction has.
    ComputeBudget,
    /// A route through a venue the deploy's config has no live row for.
    VenueNotAllowed(VenueId),
    /// The deploy's config cannot be used.
    RouterConfig(&'static str),
    /// A route the build does not take, with the rule.
    Unbuildable(&'static str),
    /// An exact-in cycle falls short of the requested profit.
    NoCycle,
}

impl Declined {
    /// **Every label there is**: a leg's seven ([`Decline::LABELS`]), then
    /// the assembler's own, in the order of the variants.
    pub const LABELS: [&'static str; 20] = [
        Decline::LABELS[0],
        Decline::LABELS[1],
        Decline::LABELS[2],
        Decline::LABELS[3],
        Decline::LABELS[4],
        Decline::LABELS[5],
        Decline::LABELS[6],
        "pool_missing",
        "token_program",
        "shared_account",
        "wire_limit",
        "wire",
        "program_hop_limit",
        "transfer_guard",
        "platform_fee",
        "compute_budget",
        "venue_not_allowed",
        "router_config",
        "unbuildable",
        "no_cycle",
    ];

    /// A fixed string, so that declines can be counted. The match has no
    /// wildcard: a variant without its label does not compile.
    pub fn label(&self) -> &'static str {
        match self {
            Declined::Leg { why, .. } => why.label(),
            Declined::PoolMissing(_) => Declined::LABELS[7],
            Declined::TokenProgram(_) => Declined::LABELS[8],
            Declined::SharedAccount(_) => Declined::LABELS[9],
            Declined::WireLimit => Declined::LABELS[10],
            Declined::Wire(_) => Declined::LABELS[11],
            Declined::ProgramHopLimit => Declined::LABELS[12],
            Declined::TransferGuard(_) => Declined::LABELS[13],
            Declined::PlatformFee(_) => Declined::LABELS[14],
            Declined::ComputeBudget => Declined::LABELS[15],
            Declined::VenueNotAllowed(_) => Declined::LABELS[16],
            Declined::RouterConfig(_) => Declined::LABELS[17],
            Declined::Unbuildable(_) => Declined::LABELS[18],
            Declined::NoCycle => Declined::LABELS[19],
        }
    }
}

impl fmt::Display for Declined {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Declined::Leg { route, step, why } => write!(f, "route {route}, step {step}: {why}"),
            Declined::PoolMissing(pool) => write!(f, "the pool {pool} is not held"),
            Declined::TokenProgram(mint) => write!(f, "the token program of {mint} is not known"),
            Declined::SharedAccount(account) => {
                write!(f, "two routes of the split write {account}")
            }
            Declined::WireLimit => f.write_str("past what a message carries"),
            Declined::Wire(why) => write!(f, "wire: {why}"),
            Declined::ProgramHopLimit => f.write_str("more steps than the swap program runs"),
            Declined::TransferGuard(mint) => write!(f, "the transfers of {mint} are stopped"),
            Declined::PlatformFee(why) => write!(f, "platform fee: {why}"),
            Declined::ComputeBudget => f.write_str("past the compute a transaction has"),
            Declined::VenueNotAllowed(venue) => {
                write!(
                    f,
                    "venue {venue} has no live row in the swap program's config"
                )
            }
            Declined::RouterConfig(why) => write!(f, "the swap program's config: {why}"),
            Declined::Unbuildable(why) => write!(f, "unbuildable: {why}"),
            Declined::NoCycle => f.write_str("the cycle does not pay its minimum profit"),
        }
    }
}

impl std::error::Error for Declined {}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// Where a decline's label sits in [`Declined::LABELS`]. Neither match
    /// has a wildcard: a variant added to either enum without a place
    /// here does not compile.
    fn place(declined: &Declined) -> usize {
        match declined {
            Declined::Leg { why, .. } => match why {
                Decline::Layout(_) => 0,
                Decline::Config(_) => 1,
                Decline::ExactOutShape(_) => 2,
                Decline::Recipient(_) => 3,
                Decline::NotHeld(_) => 4,
                Decline::Absent(_) => 5,
                Decline::Trader(_) => 6,
            },
            Declined::PoolMissing(_) => 7,
            Declined::TokenProgram(_) => 8,
            Declined::SharedAccount(_) => 9,
            Declined::WireLimit => 10,
            Declined::Wire(_) => 11,
            Declined::ProgramHopLimit => 12,
            Declined::TransferGuard(_) => 13,
            Declined::PlatformFee(_) => 14,
            Declined::ComputeBudget => 15,
            Declined::VenueNotAllowed(_) => 16,
            Declined::RouterConfig(_) => 17,
            Declined::Unbuildable(_) => 18,
            Declined::NoCycle => 19,
        }
    }

    fn every_decline() -> Vec<Declined> {
        let leg = |why| Declined::Leg {
            route: 0,
            step: 1,
            why,
        };
        vec![
            leg(Decline::Layout("a mint not the pool's")),
            leg(Decline::Config("the config does not carry the fee")),
            leg(Decline::ExactOutShape("no pinned output this way")),
            leg(Decline::Recipient("pays only the signer")),
            leg(Decline::NotHeld(key(3))),
            leg(Decline::Absent(key(4))),
            leg(Decline::Trader("not a wallet it serves")),
            Declined::PoolMissing(key(5)),
            Declined::TokenProgram(key(6)),
            Declined::SharedAccount(key(7)),
            Declined::WireLimit,
            Declined::Wire("an offset the venue does not have"),
            Declined::ProgramHopLimit,
            Declined::TransferGuard(key(8)),
            Declined::PlatformFee("the deposit less the fee is not the first step's input"),
            Declined::ComputeBudget,
            Declined::VenueNotAllowed(VenueId(200)),
            Declined::RouterConfig("not read yet"),
            Declined::Unbuildable("a cycle through native SOL"),
            Declined::NoCycle,
        ]
    }

    /// The labels and the declines are one list: each decline reads the
    /// label at its place, every label is some decline's, none is there
    /// twice, and the words are pinned.
    #[test]
    fn every_decline_is_labelled_from_the_enum() {
        assert_eq!(
            Declined::LABELS,
            [
                "layout",
                "config",
                "exact_out_shape",
                "recipient",
                "not_held",
                "absent",
                "trader",
                "pool_missing",
                "token_program",
                "shared_account",
                "wire_limit",
                "wire",
                "program_hop_limit",
                "transfer_guard",
                "platform_fee",
                "compute_budget",
                "venue_not_allowed",
                "router_config",
                "unbuildable",
                "no_cycle",
            ]
        );
        let mut seen = [false; Declined::LABELS.len()];
        for declined in every_decline() {
            assert_eq!(
                declined.label(),
                Declined::LABELS[place(&declined)],
                "{declined:?}"
            );
            assert!(!declined.to_string().is_empty());
            seen[place(&declined)] = true;
        }
        assert!(
            seen.iter().all(|&s| s),
            "a label no decline reads: {seen:?}"
        );
        let mut unique = Declined::LABELS.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), Declined::LABELS.len());
    }

    /// The shapes keep the words an answer has always said them with.
    #[test]
    fn a_shape_says_its_word() {
        let shapes = [
            BuildShape::TokenExactIn,
            BuildShape::NativeExactIn,
            BuildShape::ExactOut,
            BuildShape::TokenExactInSplit,
        ];
        let words: Vec<_> = shapes.iter().map(|s| s.label()).collect();
        assert_eq!(
            words,
            [
                "token_exact_in",
                "native_exact_in",
                "exact_out",
                "token_exact_in_split"
            ]
        );
        assert_eq!(words, BuildShape::LABELS);
    }

    /// Where nothing is known, nothing is assumed.
    #[test]
    fn no_facts_know_nothing() {
        assert_eq!(NoFacts.fact(&key(1)), Fact::NotKnown);
        assert_eq!(Priority::default(), Priority::None);
    }
}
