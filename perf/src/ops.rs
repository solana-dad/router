//! **The calls that are measured**: each one a call a router makes on its
//! way from a request to an answer, on a recorded case.
//!
//! An operation has a name that does not change (a budget and a count are
//! kept under it) and the call. [`all`] lists them; the benchmark times
//! each one and the tests hold what each one allocates, reads and
//! derives.
//!
//! # What is counted, and how
//!
//! - **Allocations and their bytes**: by the allocator ([`crate::count`]).
//! - **Account reads**: every [`Accounts::get`], on a view of the case
//!   that writes them down ([`Traced`]).
//! - **Address derivations**: every `find` and `create` of
//!   `dad_token::pda`, which counts them under its feature `count`. A
//!   derivation costs SHA-256 and a curve test for every bump tried:
//!   microseconds, where a quote's arithmetic costs a fraction of one.
//!
//! None of the three is read off the source: a call that derives one
//! address more counts one more.
//!
//! # Every module
//!
//! [`modules`] lists the venue modules, each under the name of its folder
//! in `venues/`, and every module gets the same operations from the
//! contract alone ([`MODULE_OPS`]): opening its pool, opening it again at
//! a write, a quote, what the quote's amount is worth at the pool's spot
//! rate, and a leg, each way. A test holds the list to the folders, so
//! that a module added without its counts fails there.

use std::hint::black_box;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda;
use dad_tx::budget::{compute_limit, loaded_bytes, Creation, LegUnits};
use dad_tx::message::Message;
use dad_tx::{ix, wire};
use dad_venue::{
    Accounts, Address, Candidate, Clock, Instruction, Leg, LegReq, Mode, Pool, Query, Quoted,
    Registry, Role, Venue, Walk,
};

use crate::chain::{Chain, Standing, Traced, TRACE_ROOM, TRADER};
use crate::count::{counted, Counted};
use crate::measure::{self, Timing};

/// The slippage every leg is built with, in basis points.
const SLIPPAGE_BPS: u32 = 100;

/// The priority fee every transaction carries, in lamports.
const PRIORITY_FEE: u64 = 10_000;

/// A recent blockhash: any 32 bytes, nothing is sent.
const BLOCKHASH: [u8; 32] = [0xB1; 32];

/// The amounts a module's pool is first asked for, the largest first: the
/// first one it quotes is the one its operations use.
const AMOUNTS: [u64; 4] = [100_000_000, 10_000_000, 1_000_000, 1_000];

/// A venue module that is measured.
#[derive(Clone, Copy)]
pub struct Module {
    /// Its folder under `venues/`: the first word of its operations'
    /// names.
    pub name: &'static str,
    pub venue: &'static dyn Venue,
    /// The recorded case its pool is opened from.
    pub case: &'static str,
}

/// **The venue modules of the workspace.** A module is added here in the
/// change that adds its folder: a test compares the two.
pub fn modules() -> Vec<Module> {
    vec![
        Module {
            name: "add-decimals",
            venue: &dad_venue_add_decimals::MODULE,
            case: "add-decimals-usdc",
        },
        Module {
            name: "archer",
            venue: &dad_venue_archer::MODULE,
            case: "archer-sol-usdc",
        },
        Module {
            name: "boop-fun",
            venue: &dad_venue_boop_fun::MODULE,
            case: "boop-fun-deep",
        },
        Module {
            name: "bonkswap",
            venue: &dad_venue_bonkswap::MODULE,
            case: "bonkswap-bonk-sol",
        },
        Module {
            name: "aldrin",
            venue: &dad_venue_aldrin::MODULE,
            case: "aldrin-sol-usdc",
        },
        Module {
            name: "bankineco",
            venue: &dad_venue_bankineco::MODULE,
            case: "bankineco-usd-star",
        },
        Module {
            name: "byreal",
            venue: &dad_venue_byreal::MODULE,
            case: "byreal-sol-usd1",
        },
        Module {
            name: "crema",
            venue: &dad_venue_crema::MODULE,
            case: "crema-sol-usdc",
        },
        Module {
            name: "deriverse",
            venue: &dad_venue_deriverse::MODULE,
            case: "deriverse-sol-usdc",
        },
        Module {
            name: "dexlab",
            venue: &dad_venue_dexlab::MODULE,
            case: "dexlab-sol-usdc",
        },
        Module {
            name: "dlmm-pro",
            venue: &dad_venue_dlmm_pro::MODULE,
            case: "dlmm-pro-sol-usdc",
        },
        Module {
            name: "fluxbeam",
            venue: &dad_venue_fluxbeam::MODULE,
            case: "fluxbeam-deep",
        },
        Module {
            name: "gavel",
            venue: &dad_venue_gavel::MODULE,
            case: "gavel-deep",
        },
        Module {
            name: "guacswap",
            venue: &dad_venue_guacswap::MODULE,
            case: "guacswap-sol-usdc",
        },
        Module {
            name: "m-swap",
            venue: &dad_venue_m_swap::MODULE,
            case: "m-swap-dollars",
        },
        Module {
            name: "manifest",
            venue: &dad_venue_manifest::MODULE,
            case: "manifest-sol-usdc",
        },
        Module {
            name: "memefun",
            venue: &dad_venue_memefun::MODULE,
            case: "memefun-tapered",
        },
        Module {
            name: "metadao",
            venue: &dad_venue_metadao::MODULE,
            case: "metadao-deep",
        },
        Module {
            name: "meteora-damm-v1",
            venue: &dad_venue_meteora_damm_v1::MODULE,
            case: "meteora-damm-v1-sol-usdc",
        },
        Module {
            name: "heaven",
            venue: &dad_venue_heaven::MODULE,
            case: "heaven-deep",
        },
        Module {
            name: "helium",
            venue: &dad_venue_helium::MODULE,
            case: "helium-mobile",
        },
        Module {
            name: "huma",
            venue: &dad_venue_huma::MODULE,
            case: "huma-pst",
        },
        Module {
            name: "hylo-exchange",
            venue: &dad_venue_hylo_exchange::MODULE,
            case: "hylo-exchange-cbbtc",
        },
        Module {
            name: "jup-earn",
            venue: &dad_venue_jup_earn::MODULE,
            case: "jup-earn-usdc",
        },
        Module {
            name: "juplend",
            venue: &dad_venue_juplend::MODULE,
            case: "juplend-jupusd",
        },
        Module {
            name: "meteora-damm-v2",
            venue: &dad_venue_meteora_damm_v2::MODULE,
            case: "meteora-damm-v2-only-b",
        },
        Module {
            name: "meteora-dbc",
            venue: &dad_venue_meteora_dbc::MODULE,
            case: "meteora-dbc-sol",
        },
        Module {
            name: "meteora-dlmm",
            venue: &dad_venue_meteora_dlmm::MODULE,
            case: "meteora-dlmm-sol-usdc",
        },
        Module {
            name: "moonit",
            venue: &dad_venue_moonit::MODULE,
            case: "moonit-product",
        },
        Module {
            name: "omnipair",
            venue: &dad_venue_omnipair::MODULE,
            case: "omnipair-meta-usdc",
        },
        Module {
            name: "orca-v1",
            venue: &dad_venue_orca_v1::MODULE,
            case: "orca-v1-sol-usdc",
        },
        Module {
            name: "orca-v2",
            venue: &dad_venue_orca_v2::MODULE,
            case: "orca-v2-sol-usdc",
        },
        Module {
            name: "openbook-v2",
            venue: &dad_venue_openbook_v2::MODULE,
            case: "openbook-v2-deep",
        },
        Module {
            name: "orca-whirlpool",
            venue: &dad_venue_orca_whirlpool::MODULE,
            case: "orca-whirlpool-sol-usdc",
        },
        Module {
            name: "pancakeswap",
            venue: &dad_venue_pancakeswap::MODULE,
            case: "pancakeswap-sol-usdc",
        },
        Module {
            name: "scale-amm",
            venue: &dad_venue_scale_amm::MODULE,
            case: "scale-amm-sol",
        },
        Module {
            name: "stabble-clmm",
            venue: &dad_venue_stabble_clmm::MODULE,
            case: "stabble-clmm-usdc-usdt",
        },
        Module {
            name: "penguin",
            venue: &dad_venue_penguin::MODULE,
            case: "penguin-sol-usdc",
        },
        Module {
            name: "perena",
            venue: &dad_venue_perena::MODULE,
            case: "perena-usdc-usdg",
        },
        Module {
            name: "pumpfun",
            venue: &dad_venue_pumpfun::MODULE,
            case: "pumpfun-sol",
        },
        Module {
            name: "pumpswap",
            venue: &dad_venue_pumpswap::MODULE,
            case: "pumpswap-sol",
        },
        Module {
            name: "raydium-clmm",
            venue: &dad_venue_raydium_clmm::MODULE,
            case: "raydium-clmm-sol-usdc",
        },
        Module {
            name: "raydium-cpmm",
            venue: &dad_venue_raydium_cpmm::MODULE,
            case: "raydium-cpmm-sol-usdc",
        },
        Module {
            name: "raydium-launchlab",
            venue: &dad_venue_raydium_launchlab::MODULE,
            case: "raydium-launchlab-usd1",
        },
        Module {
            name: "raydium-v4",
            venue: &dad_venue_raydium_v4::MODULE,
            case: "raydium-v4-sol-usdc",
        },
        Module {
            name: "rise",
            venue: &dad_venue_rise::MODULE,
            case: "rise-deep",
        },
        Module {
            name: "saros",
            venue: &dad_venue_saros::MODULE,
            case: "saros-sol-usdc",
        },
        Module {
            name: "saros-dlmm",
            venue: &dad_venue_saros_dlmm::MODULE,
            case: "saros-dlmm-usdc-usdt",
        },
        Module {
            name: "stepn",
            venue: &dad_venue_stepn::MODULE,
            case: "stepn-sol-usdc",
        },
        Module {
            name: "token-swap",
            venue: &dad_venue_token_swap::MODULE,
            case: "token-swap-sol-usdt",
        },
        Module {
            name: "saber",
            venue: &dad_venue_saber::MODULE,
            case: "saber-usdc-usdt",
        },
        Module {
            name: "sanctum-infinity",
            venue: &dad_venue_sanctum_infinity::MODULE,
            case: "sanctum-infinity-inf",
        },
        Module {
            name: "sendfun-amm",
            venue: &dad_venue_sendfun_amm::MODULE,
            case: "sendfun-amm-deep",
        },
        Module {
            name: "sendfun-launchpad",
            venue: &dad_venue_sendfun_launchpad::MODULE,
            case: "sendfun-launchpad-deep",
        },
        Module {
            name: "trends",
            venue: &dad_venue_trends::MODULE,
            case: "trends-deep",
        },
        Module {
            name: "virtuals",
            venue: &dad_venue_virtuals::MODULE,
            case: "virtuals-deep",
        },
        Module {
            name: "sanctum-multi",
            venue: &dad_venue_sanctum_multi::MODULE,
            case: "sanctum-multi-39-validators",
        },
        Module {
            name: "sanctum-single",
            venue: &dad_venue_sanctum_single::MODULE,
            case: "sanctum-single-bybit",
        },
        Module {
            name: "sanctum-sols",
            venue: &dad_venue_sanctum_sols::MODULE,
            case: "sanctum-sols-swsol",
        },
        Module {
            name: "solayer",
            venue: &dad_venue_solayer::MODULE,
            case: "solayer-sonic",
        },
        Module {
            name: "stabble-stable",
            venue: &dad_venue_stabble_stable::MODULE,
            case: "stabble-stable-usdt-usdc",
        },
        Module {
            name: "stabble-weighted",
            venue: &dad_venue_stabble_weighted::MODULE,
            case: "stabble-weighted-usdc-sol",
        },
        Module {
            name: "stableswap",
            venue: &dad_venue_stableswap::MODULE,
            case: "stableswap-usdc-usdt",
        },
        Module {
            name: "stake-pool",
            venue: &dad_venue_stake_pool::MODULE,
            case: "stake-pool-referral",
        },
        Module {
            name: "vault-liquid",
            venue: &dad_venue_vault_liquid::MODULE,
            case: "vault-liquid-jupsol",
        },
        Module {
            name: "voltr",
            venue: &dad_venue_voltr::MODULE,
            case: "voltr-token-2022",
        },
        Module {
            name: "xorca",
            venue: &dad_venue_xorca::MODULE,
            case: "xorca-vault",
        },
    ]
}

/// **What every module is measured on**, after its name and a dot: its
/// pool opened from its account, opened again when the account is
/// written, what a quote reads, a quote each way on a pool that is
/// followed, the first quote each way of a pool just opened, a leg each
/// way, its row, and what the quote's amount is worth at the pool's spot
/// rate each way; and, for a state whose accounts stand
/// (`Pool::work_out`), what working a pool out costs, and each quote and
/// spot answer of the pool worked out (`.worked`); and the route of one
/// step on the pool each way, its shape and its build, and the buy's
/// build for a new wallet ([`crate::route`]). A module of [`ONE_WAY`] has
/// those of its way, and its one build for a new wallet.
pub const MODULE_OPS: [&str; 22] = [
    "open",
    "reopen",
    "reads",
    "quote.buy",
    "quote.sell",
    "quote.buy.opened",
    "quote.sell.opened",
    "leg.buy",
    "leg.sell",
    "row",
    "at_spot.buy",
    "at_spot.sell",
    "work_out",
    "quote.buy.worked",
    "quote.sell.worked",
    "at_spot.buy.worked",
    "at_spot.sell.worked",
    "shape.buy",
    "shape.sell",
    "build.buy",
    "build.sell",
    "build.new-wallet",
];

/// **The modules that declare a small-trade bound**
/// (`Pool::small_trade_bound`): each is measured on it too, each way, at
/// the amount its spot answer is (`small_trade_bound.buy`,
/// `small_trade_bound.sell`). A module that declares none answers it from
/// the contract's default, which reads nothing.
pub const DECLARES_A_BOUND: [&str; 20] = [
    "boop-fun",
    "dexlab",
    "fluxbeam",
    "gavel",
    "heaven",
    "m-swap",
    "memefun",
    "meteora-damm-v1",
    "moonit",
    "orca-v1",
    "orca-v2",
    "penguin",
    "saber",
    "saros",
    "stepn",
    "token-swap",
    "stabble-stable",
    "stabble-weighted",
    "trends",
    "virtuals",
];

/// **The calls a module's first use is counted on**, in the order they are
/// made on a pool just opened ([`first_calls`]).
pub const FIRST_CALLS: [&str; 9] = [
    "open",
    "reads",
    "quote.buy",
    "quote.sell",
    "leg.buy",
    "leg.sell",
    "reopen",
    "at_spot.buy",
    "at_spot.sell",
];

/// **The modules measured one way**, and the way: their pools take one
/// amount in exactly on one side only. Helium's treasury and xORCA's vault
/// have no other way; what a vault-liquid pool sells is asked for exact
/// out.
pub const ONE_WAY: [(&str, &str); 3] = [
    ("helium", "sell"),
    ("vault-liquid", "sell"),
    ("xorca", "buy"),
];

/// The pair a venue is measured on, by its name, where its case's first
/// swaps one way alone: hyUSD is not redeemed as the case was recorded.
const PAIR: [(&str, u16); 1] = [("HyloExchange", 1)];

/// The pair `venue` is measured on: the first, but for those of `PAIR`.
pub fn pair_of(venue: &dyn Venue) -> u16 {
    let name = venue.info().name;
    PAIR.iter().find(|of| of.0 == name).map_or(0, |of| of.1)
}

/// The ways the module `name` is measured, the buy first.
pub fn ways(name: &str) -> &'static [&'static str] {
    match ONE_WAY.iter().find(|(module, _)| *module == name) {
        Some((_, "buy")) => &["buy"],
        Some(_) => &["sell"],
        None => &["buy", "sell"],
    }
}

/// `calls` ([`MODULE_OPS`], [`FIRST_CALLS`]) as they are made on the
/// module `name`: without those of a way it is not measured.
pub fn calls_of(name: &str, calls: &[&'static str]) -> Vec<&'static str> {
    let ways = ways(name);
    let other = |part: &str| matches!(part, "buy" | "sell") && !ways.contains(&part);
    calls
        .iter()
        .copied()
        .filter(|call| !call.split('.').any(other))
        .collect()
}

/// What one call did, besides taking time. Every number is exact: the
/// same on every run and under both profiles, whatever the machine does,
/// for one toolchain and one width of pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    /// Allocations and reallocations.
    pub allocations: u64,
    /// The bytes they asked for.
    pub bytes: u64,
    /// Accounts read through [`Accounts::get`].
    pub reads: u64,
    /// Program-derived addresses computed.
    pub derivations: u64,
}

type Call = Box<dyn FnMut(&dyn Accounts)>;
type Once = Box<dyn FnOnce(&dyn Accounts)>;
type Prepare = Box<dyn FnMut(&dyn Accounts) -> Once>;

enum Body {
    /// The same call every time.
    Each(Call),
    /// A call that is only itself the first time: what it is made on is
    /// made again for every call, and making it is neither timed nor
    /// counted.
    Fresh(Prepare),
}

/// A call that is measured.
pub struct Op {
    /// The name budgets and counts are kept under.
    pub name: String,
    /// What this run of it is: the case, the amount, the turns.
    pub what: String,
    chain: Option<Rc<Chain>>,
    body: Body,
}

impl Op {
    pub(crate) fn new(
        name: impl Into<String>,
        what: impl Into<String>,
        call: impl FnMut(&dyn Accounts) + 'static,
    ) -> Op {
        Op {
            name: name.into(),
            what: what.into(),
            chain: None,
            body: Body::Each(Box::new(call)),
        }
    }

    /// An operation whose call runs on what `prepare` makes, made again
    /// for every call.
    pub(crate) fn fresh(
        name: impl Into<String>,
        what: impl Into<String>,
        prepare: impl FnMut(&dyn Accounts) -> Once + 'static,
    ) -> Op {
        Op {
            name: name.into(),
            what: what.into(),
            chain: None,
            body: Body::Fresh(Box::new(prepare)),
        }
    }

    /// The call reads `chain`.
    pub(crate) fn on(mut self, chain: &Rc<Chain>) -> Op {
        self.chain = Some(Rc::clone(chain));
        self
    }

    /// One call, on the accounts as they are.
    pub fn call(&mut self) {
        let accounts: &dyn Accounts = match &self.chain {
            Some(chain) => &**chain,
            None => &(),
        };
        match &mut self.body {
            Body::Each(call) => call(accounts),
            Body::Fresh(prepare) => prepare(accounts)(accounts),
        }
    }

    /// **What one call allocates, reads and derives**, and the accounts it
    /// read, in order. The call is made once before it is counted: what a
    /// first call sets up for the process is not what a call costs.
    pub fn counted(&mut self) -> (Counts, Vec<Address>) {
        self.call();
        let accounts: &dyn Accounts = match &self.chain {
            Some(chain) => &**chain,
            None => &(),
        };
        let traced = Traced::new(accounts);
        let ((), made, derivations) = match &mut self.body {
            Body::Each(call) => count_one(|| call(&traced)),
            Body::Fresh(prepare) => {
                let once = prepare(accounts);
                count_one(|| once(&traced))
            }
        };
        let read = traced.into_read();
        assert!(
            read.len() <= TRACE_ROOM,
            "{}: more reads than the trace has room for: its growth was counted",
            self.name
        );
        let counts = Counts {
            allocations: made.allocations,
            bytes: made.bytes,
            reads: read.len() as u64,
            derivations,
        };
        (counts, read)
    }

    /// [`Op::counted`], the numbers alone.
    pub fn counts(&mut self) -> Counts {
        self.counted().0
    }

    /// **How long one call takes**, timed for about `budget`.
    pub fn time(&mut self, budget: Duration, clock: f64) -> Timing {
        let accounts: &dyn Accounts = match &self.chain {
            Some(chain) => &**chain,
            None => &(),
        };
        match &mut self.body {
            Body::Each(call) => measure::time(&mut || call(accounts), budget, clock),
            Body::Fresh(prepare) => measure::time_prepared(
                &mut || prepare(accounts),
                &mut |once: Once| once(accounts),
                budget,
                clock,
            ),
        }
    }
}

/// What `call` answered, what it asked of the allocator, and how many
/// addresses it derived, on this thread.
fn count_one<T>(call: impl FnOnce() -> T) -> (T, Counted, u64) {
    let derived = pda::count::derived();
    let (out, made) = counted(call);
    (out, made, pda::count::derived() - derived)
}

/// Addresses that are nobody's, reproducible.
fn wallets(n: usize) -> Vec<Address> {
    let mut state = 0x5eed_u64;
    (0..n)
        .map(|_| {
            let mut bytes = [0u8; 32];
            for word in bytes.chunks_mut(8) {
                // splitmix64.
                state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = state;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                word.copy_from_slice(&(z ^ (z >> 31)).to_le_bytes());
            }
            Address::new_from_array(bytes)
        })
        .collect()
}

fn query<'a>(
    accounts: &'a dyn Accounts,
    clock: &'a Clock,
    input: Address,
    amount: u64,
    mode: Mode,
) -> Query<'a> {
    Query {
        accounts,
        clock,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

/// A swap of `input` for the trader, as a quote priced it.
fn request(pool: &dyn Pool, input: Address, amount: u64, quoted: &Quoted, mode: Mode) -> LegReq {
    let output = pool
        .pair()
        .other(&input)
        .map_or(Address::default(), |side| side.mint);
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input,
        output,
        amount_in,
        amount_out,
        slippage_bps: SLIPPAGE_BPS,
        mode,
        walk_steps: quoted.walk_steps,
        walk: Walk::WIDEST,
    }
}

/// A leg built again for a known wallet, with the same address memory as
/// the assembler. The cache is primed outside the measured call.
fn warm_leg(
    ops: &mut Vec<Op>,
    name: String,
    chain: &Rc<Chain>,
    pool: &Arc<dyn Pool>,
    req: LegReq,
) -> Result<(), String> {
    let mut atas = pda::Atas::default();
    let clock = chain.clock();
    atas.lent(|| pool.leg(&req, &**chain, &clock))
        .map_err(|why| format!("{name}: {why}"))?;
    let pool = Arc::clone(pool);
    ops.push(
        Op::new(
            name,
            "a leg for a wallet whose addresses are held",
            move |accounts| {
                black_box(
                    atas.lent(|| pool.leg(&req, accounts, &clock))
                        .expect("the warmed leg"),
                );
            },
        )
        .on(chain),
    );
    Ok(())
}

/// The most token accounts of a leg whose creations are kept: more than
/// any module's leg names.
const CREATIONS_MOST: usize = 8;

/// **The creations a transaction carries, as its compute limit counts
/// them**, kept beside its instructions with no allocation of their own:
/// a leg names few token accounts.
#[derive(Clone, Copy)]
struct Creations {
    kept: [Creation; CREATIONS_MOST],
    len: usize,
}

impl Creations {
    fn as_slice(&self) -> &[Creation] {
        &self.kept[..self.len]
    }
}

/// The instructions of a transaction around `leg`: the compute budget,
/// the token accounts the leg needs, what the venue wants first, the
/// venue's instruction. Version 1 carries the budget in its header:
/// `budget` is `None` there. And what the limit is told of each token
/// account's creation, which `dad-tx` makes with the instruction from
/// what `chain` holds at the account's address.
///
/// The error says why there is no transaction.
fn around(
    chain: &Chain,
    leg: &Leg,
    budget: Option<(u32, u64)>,
) -> Result<(Vec<Instruction>, Creations), &'static str> {
    let mut instructions = match budget {
        Some((units, fee)) => ix::compute_budget(units, fee),
        None => Vec::new(),
    };
    let mut creations = Creations {
        kept: [Creation::Found { bump: 0 }; CREATIONS_MOST],
        len: 0,
    };
    for account in &leg.token_accounts {
        let (create, creation) = ix::create_associated_account(
            &TRADER,
            &account.owner,
            &account.mint,
            &account.token_program,
            chain,
        )
        .ok_or("a token account of the leg has no address, or is not its owner's of its mint")?;
        instructions.push(create);
        *creations
            .kept
            .get_mut(creations.len)
            .ok_or("the leg names more token accounts than the measurement keeps")? = creation;
        creations.len += 1;
    }
    instructions.extend(leg.before.iter().cloned());
    instructions.push(leg.swap.clone());
    Ok((instructions, creations))
}

/// What a transaction around `leg` declares: its compute limit and the
/// bytes of the accounts it loads.
fn budgets(
    registry: &Registry,
    chain: &Chain,
    pool: &dyn Pool,
    req: &LegReq,
    leg: &Leg,
    instructions: &[Instruction],
    creations: &[Creation],
) -> (u32, u32) {
    let units = LegUnits::of(pool.info(), req, leg);
    let limit = match compute_limit(&[units], creations) {
        Ok((limit, _)) => limit,
        Err(over) => over,
    };
    let loaded = loaded_bytes(
        &TRADER,
        instructions,
        |key| chain.len_of(key),
        |program| registry.image(program),
    );
    (limit, loaded)
}

/// **The transaction around one leg of `module`**: the instructions, the
/// message, the budgets, the bytes of both versions, their base64, and
/// all of it from the request.
fn transaction(
    ops: &mut Vec<Op>,
    module: &str,
    registry: &Rc<Registry>,
    chain: &Rc<Chain>,
    pool: &Arc<dyn Pool>,
    req: LegReq,
) -> Result<(), String> {
    let clock = chain.clock();
    let leg = pool
        .leg(&req, &**chain, &clock)
        .map_err(|decline| format!("{module}: {decline}"))?;
    let no_transaction = |why: &str| format!("{module}: {why}");
    let (v0_instructions, _) =
        around(chain, &leg, Some((200_000, PRIORITY_FEE))).map_err(no_transaction)?;
    let (v1_instructions, creations) = around(chain, &leg, None).map_err(no_transaction)?;
    let v0 = wire::v0(&TRADER, &v0_instructions, &BLOCKHASH).map_err(|e| e.to_string())?;
    let (limit, loaded) = budgets(
        registry,
        chain,
        &**pool,
        &req,
        &leg,
        &v1_instructions,
        creations.as_slice(),
    );
    let config = wire::Config::budget(limit, loaded, PRIORITY_FEE);
    let v1 = wire::v1(&TRADER, &v1_instructions, &BLOCKHASH, &config).map_err(|e| e.to_string())?;
    let shape = format!(
        "{} instructions, {} accounts, {} token accounts created",
        v0_instructions.len(),
        dad_tx::message::keys(&TRADER, &v0_instructions),
        leg.token_accounts.len(),
    );

    {
        let (chain, leg) = (Rc::clone(chain), leg.clone());
        ops.push(Op::new(
            format!("tx.{module}.instructions"),
            shape.clone(),
            move |_| {
                black_box(
                    around(&chain, &leg, Some((200_000, PRIORITY_FEE)))
                        .map(|(instructions, _)| instructions)
                        .ok(),
                );
            },
        ));
    }
    {
        let instructions = v0_instructions.clone();
        ops.push(Op::new(format!("tx.{module}.compile"), shape, move |_| {
            black_box(Message::compile(&TRADER, &instructions).ok());
        }));
    }
    {
        let (registry, chain, pool) = (Rc::clone(registry), Rc::clone(chain), Arc::clone(pool));
        let (leg, instructions) = (leg, v1_instructions.clone());
        ops.push(Op::new(
            format!("tx.{module}.budgets"),
            format!("compute limit {limit}, loaded bytes {loaded}"),
            move |_| {
                black_box(budgets(
                    &registry,
                    &chain,
                    &*pool,
                    &req,
                    &leg,
                    &instructions,
                    creations.as_slice(),
                ));
            },
        ));
    }
    {
        let instructions = v0_instructions;
        ops.push(Op::new(
            format!("tx.{module}.v0"),
            format!("{} bytes", v0.bytes().len()),
            move |_| {
                black_box(wire::v0(&TRADER, &instructions, &BLOCKHASH).ok());
            },
        ));
    }
    {
        let instructions = v1_instructions;
        ops.push(Op::new(
            format!("tx.{module}.v1"),
            format!("{} bytes", v1.bytes().len()),
            move |_| {
                black_box(wire::v1(&TRADER, &instructions, &BLOCKHASH, &config).ok());
            },
        ));
    }
    {
        let bytes = v1.bytes().to_vec();
        ops.push(Op::new(
            format!("tx.{module}.base64"),
            format!("{} bytes", bytes.len()),
            move |_| {
                black_box(wire::base64(&bytes));
            },
        ));
    }
    {
        let (registry, held, pool) = (Rc::clone(registry), Rc::clone(chain), Arc::clone(pool));
        ops.push(
            Op::new(
                format!("build.{module}"),
                "without wallet address memory: the leg, instructions, budgets, version 1, base64",
                move |accounts| {
                    let Ok(leg) = pool.leg(&req, accounts, &clock) else {
                        return;
                    };
                    let Ok((instructions, creations)) = around(&held, &leg, None) else {
                        return;
                    };
                    let (limit, loaded) = budgets(
                        &registry,
                        &held,
                        &*pool,
                        &req,
                        &leg,
                        &instructions,
                        creations.as_slice(),
                    );
                    let config = wire::Config::budget(limit, loaded, PRIORITY_FEE);
                    let unsigned = wire::v1(&TRADER, &instructions, &BLOCKHASH, &config).ok();
                    black_box(unsigned.map(|unsigned| unsigned.base64()));
                },
            )
            .on(chain),
        );
    }
    Ok(())
}

/// **The pool of a case, as its module finds it**: the account the module
/// calls a pool, opened from its address, or from the mint whose pool it
/// is where the account does not name its mint.
fn candidate(venue: &dyn Venue, chain: &Chain) -> Result<Candidate, String> {
    let info = venue.info();
    let keys = chain.keys();
    for key in &keys {
        let is_pool = chain
            .held(key)
            .is_some_and(|account| info.role(&account.owner, &account.data) == Some(Role::Pool));
        if !is_pool {
            continue;
        }
        let direct = Candidate {
            pair: pair_of(venue),
            ..Candidate::account(*key)
        };
        if venue.open(&direct, chain).is_ok() {
            return Ok(direct);
        }
        let derived = keys
            .iter()
            .flat_map(|mint| venue.derive(mint))
            .find(|found| found.pool == *key && venue.open(found, chain).is_ok());
        if let Some(found) = derived {
            return Ok(found);
        }
    }
    Err(format!("{}: a case with no pool that opens", info.name))
}

/// The step of a route that swaps `amount` of `input` on `pool`, exact
/// in, as `quoted`.
fn step(pool: &dyn Pool, input: Address, amount: u64, quoted: &Quoted) -> dad_search::route::Step {
    dad_search::route::Step {
        pool: pool.key(),
        input,
        output: pool.pair().other(&input).map_or(input, |side| side.mint),
        amount_in: amount,
        amount_out: quoted.amount,
        fee_amount: quoted.fee_amount,
        fee_mint: quoted.fee_mint,
        walk: Walk::WIDEST,
        walk_steps: quoted.walk_steps,
        ..dad_search::route::Step::default()
    }
}

/// The first of [`AMOUNTS`] the pool quotes for `input`, with its quote.
fn first_quoted(pool: &dyn Pool, chain: &Chain, input: Address) -> Result<(u64, Quoted), String> {
    let clock = chain.clock();
    AMOUNTS
        .iter()
        .find_map(|amount| {
            pool.quote(&query(chain, &clock, input, *amount, Mode::ExactIn))
                .ok()
                .map(|quoted| (*amount, quoted))
        })
        .ok_or_else(|| format!("{}: no amount is quoted", pool.key()))
}

/// The mint the way `side` takes in.
fn input_of(pool: &dyn Pool, side: &str) -> Address {
    let pair = pool.pair();
    if side == "buy" {
        pair.quote.mint
    } else {
        pair.base.mint
    }
}

/// A swap a pool quotes: its way, what goes in, and the quote.
type Swap = (&'static str, Address, u64, Quoted);

/// **The swaps the module `name` is measured on**, one each way: the
/// first of [`AMOUNTS`] the pool quotes, and where it is measured both
/// ways the first whose purchase it also buys back.
fn swaps(name: &str, pool: &dyn Pool, chain: &Chain) -> Result<Vec<Swap>, String> {
    let clock = chain.clock();
    let of = |spend: u64| {
        let mut amount = spend;
        ways(name)
            .iter()
            .map(|side| {
                let input = input_of(pool, side);
                let q = query(chain, &clock, input, amount, Mode::ExactIn);
                let quoted = pool.quote(&q).ok()?;
                let swap = (*side, input, amount, quoted);
                amount = quoted.amount;
                Some(swap)
            })
            .collect::<Option<Vec<Swap>>>()
    };
    AMOUNTS
        .iter()
        .find_map(|spend| of(*spend))
        .ok_or_else(|| format!("{}: no amount is quoted", pool.key()))
}

/// A module's pool, opened, and the swaps its operations were made of.
struct Opened {
    chain: Rc<Chain>,
    candidate: Candidate,
    pool: Arc<dyn Pool>,
    /// What the buy spends and what it was quoted: the sale, of a module
    /// that only sells.
    buy: (u64, Quoted),
    /// The leg of the buy.
    buy_req: LegReq,
}

/// **The operations every module has** ([`MODULE_OPS`]), from the
/// contract alone: nothing here names a venue.
fn module(ops: &mut Vec<Op>, module: &Module) -> Result<Opened, String> {
    let Module { name, venue, case } = *module;
    let chain = Rc::new(Chain::recorded(case)?);
    let clock = chain.clock();
    let candidate = candidate(venue, &chain)?;
    let pool = venue
        .open(&candidate, &*chain)
        .map_err(|refusal| format!("{case}: {refusal}"))?;
    let sides = swaps(name, &*pool, &chain)?;
    let (_, first, spend, bought) = sides[0];

    ops.push(
        Op::new(
            format!("{name}.open"),
            format!("{case}: the pool from its account"),
            move |accounts| {
                black_box(venue.open(&candidate, accounts).ok());
            },
        )
        .on(&chain),
    );
    {
        let pool = Arc::clone(&pool);
        ops.push(
            Op::new(
                format!("{name}.reopen"),
                format!(
                    "{case}: the pool again at a write: {}",
                    match pool.reopen(&*chain) {
                        Some(_) => "the module reopens it",
                        None => "the module carries nothing over, the venue opens it",
                    }
                ),
                move |accounts| {
                    black_box(match pool.reopen(accounts) {
                        Some(again) => again.ok(),
                        None => venue.open(&candidate, accounts).ok(),
                    });
                },
            )
            .on(&chain),
        );
    }
    {
        let pool = Arc::clone(&pool);
        ops.push(
            Op::new(
                format!("{name}.reads"),
                format!("{case}: what the widest quote reads"),
                move |accounts| {
                    black_box(pool.reads(&first, Walk::WIDEST, accounts));
                },
            )
            .on(&chain),
        );
    }
    let buy_req = request(&*pool, first, spend, &bought, Mode::ExactIn);
    // What each side's amount is worth at the spot rate, listed after the
    // module's row, and the pool worked out, after that.
    let mut worth = Vec::new();
    let mut worked = Vec::new();
    let stands = worked_out(
        &again(venue, &candidate, &*pool, &chain)?,
        venue,
        &candidate,
        &chain,
    )?;
    {
        let stands = Arc::clone(&stands);
        worked.push(
            Op::fresh(
                format!("{name}.work_out"),
                format!(
                    "{case}: the pool opened again at a write, worked out: {} bytes past its own {}",
                    stands.prepared_bytes(),
                    size_of_val(&*stands)
                ),
                move |accounts| {
                    let mut opened = match stands.reopen(accounts) {
                        Some(opened) => opened.ok(),
                        None => venue.open(&candidate, accounts).ok(),
                    };
                    Box::new(move |accounts: &dyn Accounts| {
                        if let Some(pool) = opened.as_mut().and_then(Arc::get_mut) {
                            pool.work_out(&Standing(accounts));
                        }
                        black_box(opened);
                    })
                },
            )
            .on(&chain),
        );
    }
    for &(side, input, amount, quoted) in &sides {
        let req = request(&*pool, input, amount, &quoted, Mode::ExactIn);
        let turns = quoted
            .walk_steps
            .map_or(String::new(), |turns| format!(", {turns} turns"));
        for what in ["quote", "at_spot", "small_trade_bound"] {
            if what == "small_trade_bound" && !DECLARES_A_BOUND.contains(&name) {
                continue;
            }
            let pool = Arc::clone(&stands);
            worked.push(
                Op::new(
                    format!("{name}.{what}.{side}.worked"),
                    format!("{case}: {amount} atoms in, the pool worked out{turns}"),
                    move |accounts| {
                        let standing = Standing(accounts);
                        let q = query(&standing, &clock, input, amount, Mode::ExactIn);
                        match what {
                            "quote" => drop(black_box(pool.quote(&q).ok())),
                            "at_spot" => drop(black_box(pool.at_spot(&q).ok())),
                            _ => drop(black_box(pool.small_trade_bound(&q))),
                        }
                    },
                )
                .on(&chain),
            );
        }
        {
            let pool = Arc::clone(&pool);
            ops.push(
                Op::new(
                    format!("{name}.quote.{side}"),
                    format!("{case}: {amount} atoms in{turns}"),
                    move |accounts| {
                        black_box(
                            pool.quote(&query(accounts, &clock, input, amount, Mode::ExactIn))
                                .ok(),
                        );
                    },
                )
                .on(&chain),
            );
        }
        ops.push(
            Op::fresh(
                format!("{name}.quote.{side}.opened"),
                format!("{case}: {amount} atoms in, the first quote of a pool just opened"),
                move |accounts| {
                    let pool = venue.open(&candidate, accounts).ok();
                    Box::new(move |accounts: &dyn Accounts| {
                        black_box(pool.and_then(|pool| {
                            pool.quote(&query(accounts, &clock, input, amount, Mode::ExactIn))
                                .ok()
                        }));
                    })
                },
            )
            .on(&chain),
        );
        {
            let pool = Arc::clone(&pool);
            worth.push(
                Op::new(
                    format!("{name}.at_spot.{side}"),
                    format!("{case}: what {amount} atoms in are worth at the spot rate"),
                    move |accounts| {
                        black_box(
                            pool.at_spot(&query(accounts, &clock, input, amount, Mode::ExactIn))
                                .ok(),
                        );
                    },
                )
                .on(&chain),
            );
        }
        if DECLARES_A_BOUND.contains(&name) {
            let pool = Arc::clone(&pool);
            let bound =
                pool.small_trade_bound(&query(&*chain, &clock, input, amount, Mode::ExactIn));
            worth.push(
                Op::new(
                    format!("{name}.small_trade_bound.{side}"),
                    format!(
                        "{case}: the most {amount} atoms in are paid over their spot answer, \
                         {bound}"
                    ),
                    move |accounts| {
                        black_box(pool.small_trade_bound(&query(
                            accounts,
                            &clock,
                            input,
                            amount,
                            Mode::ExactIn,
                        )));
                    },
                )
                .on(&chain),
            );
        }
        let leg = pool
            .leg(&req, &*chain, &clock)
            .map_err(|decline| format!("{case}: a {side}: {decline}"))?;
        warm_leg(ops, format!("{name}.leg.{side}.warm"), &chain, &stands, req)?;
        let pool = Arc::clone(&pool);
        ops.push(
            Op::new(
                format!("{name}.leg.{side}"),
                format!(
                    "{case}: {} accounts named, {} token accounts",
                    leg.swap.accounts.len(),
                    leg.token_accounts.len()
                ),
                move |accounts| {
                    black_box(pool.leg(&req, accounts, &clock).ok());
                },
            )
            .on(&chain),
        );
    }
    ops.push(Op::new(
        format!("{name}.row"),
        "the venue's 96 bytes in the config",
        move |_| {
            black_box(venue.row().of(venue.info()).map(|row| row.encode()).ok());
        },
    ));
    ops.extend(worth);
    ops.extend(worked);
    // The route of one step on the pool, each way: its shape, its build.
    let sides = sides
        .iter()
        .map(|(side, input, amount, quoted)| (*side, step(&*pool, *input, *amount, quoted)));
    crate::route::ops(ops, name, case, &chain, venue, &pool, sides)?;
    Ok(Opened {
        chain,
        candidate,
        pool,
        buy: (spend, bought),
        buy_req,
    })
}

/// `pool` opened again on `chain`, its list read, as a follower has it; the
/// venue's where the module carries nothing over.
fn again(
    venue: &dyn Venue,
    candidate: &Candidate,
    pool: &dyn Pool,
    chain: &Chain,
) -> Result<Arc<dyn Pool>, String> {
    let pair = pool.pair();
    for mint in [pair.base.mint, pair.quote.mint] {
        black_box(pool.reads(&mint, Walk::WIDEST, chain));
    }
    pool.reopen(chain)
        .unwrap_or_else(|| venue.open(candidate, chain))
        .map_err(|refusal| refusal.to_string())
}

/// `pool` opened again and worked out of `chain` as it stands.
fn worked_out(
    pool: &Arc<dyn Pool>,
    venue: &dyn Venue,
    candidate: &Candidate,
    chain: &Chain,
) -> Result<Arc<dyn Pool>, String> {
    let mut opened = again(venue, candidate, &**pool, chain)?;
    Arc::get_mut(&mut opened)
        .ok_or("a pool opened again is held elsewhere")?
        .work_out(&Standing(chain));
    Ok(opened)
}

/// What a module's first calls are made on: its pool and an amount it
/// quotes, found beforehand by a process that may call the module as it
/// likes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    pub candidate: Candidate,
    /// What the first way it is measured spends.
    pub spend: u64,
}

/// What [`first_calls`] needs to know of `module`'s case before it makes
/// them.
pub fn known(module: &Module) -> Result<Known, String> {
    let chain = Chain::recorded(module.case)?;
    let candidate = candidate(module.venue, &chain)?;
    let pool = module
        .venue
        .open(&candidate, &chain)
        .map_err(|refusal| format!("{}: {refusal}", module.case))?;
    let (_, _, spend, _) = swaps(module.name, &*pool, &chain)?[0];
    Ok(Known { candidate, spend })
}

/// **What each of a module's calls costs the first time it is made**, on
/// a pool just opened: the calls of [`FIRST_CALLS`] the module has
/// ([`calls_of`]), in that order, each counted alone.
///
/// Nothing of the module runs here before the first of them: the case is
/// read from its files, and `known` was found elsewhere. So where this is
/// the first thing a thread or a process does with the module, whatever
/// the module sets up once for the thread or for the process is in these
/// counts, charged to the call that set it up. A module has no such
/// state: the counts are the same wherever this runs, and a test holds
/// them to that.
pub fn first_calls(module: &Module, known: &Known) -> Result<Vec<Counts>, String> {
    let venue = module.venue;
    let chain = Chain::recorded(module.case)?;
    let clock = chain.clock();
    let mut counts = Vec::with_capacity(FIRST_CALLS.len());
    let mut one = |call: &mut dyn FnMut(&dyn Accounts)| {
        let traced = Traced::new(&chain);
        let ((), made, derivations) = count_one(|| call(&traced));
        counts.push(Counts {
            allocations: made.allocations,
            bytes: made.bytes,
            reads: traced.into_read().len() as u64,
            derivations,
        });
    };
    let failed = |what: &str| format!("{}: the first {what} has no answer", module.case);

    let mut pool = None;
    one(&mut |accounts| pool = venue.open(&known.candidate, accounts).ok());
    let pool = pool.ok_or_else(|| failed("open"))?;

    let ways = ways(module.name);
    let mut first = None;
    one(&mut |accounts| {
        let input = input_of(&*pool, ways[0]);
        black_box(pool.reads(&input, Walk::WIDEST, accounts));
        first = Some(input);
    });
    let mut input = first.ok_or_else(|| failed("reads"))?;

    // The first way spends what is known, and the second sells what it
    // bought.
    let mut amount = known.spend;
    let mut swaps = Vec::with_capacity(ways.len());
    for side in ways {
        let mut quoted = None;
        one(&mut |accounts| {
            let asked = query(accounts, &clock, input, amount, Mode::ExactIn);
            quoted = pool.quote(&asked).ok();
        });
        let quoted = quoted.ok_or_else(|| failed(&format!("quote of a {side}")))?;
        swaps.push((side, input, amount, quoted));
        amount = quoted.amount;
        input = input_of(&*pool, "sell");
    }

    for (side, input, amount, quoted) in &swaps {
        let req = request(&*pool, *input, *amount, quoted, Mode::ExactIn);
        let mut built = false;
        one(&mut |accounts| built = black_box(pool.leg(&req, accounts, &clock)).is_ok());
        if !built {
            return Err(failed(&format!("leg of a {side}")));
        }
    }

    let mut again = false;
    one(&mut |accounts| {
        again = match pool.reopen(accounts) {
            Some(again) => black_box(again).is_ok(),
            None => black_box(venue.open(&known.candidate, accounts)).is_ok(),
        };
    });
    if !again {
        return Err(failed("reopen"));
    }

    for (side, input, amount, _) in &swaps {
        let mut worth = None;
        one(&mut |accounts| {
            let asked = query(accounts, &clock, *input, *amount, Mode::ExactIn);
            worth = black_box(pool.at_spot(&asked)).ok();
        });
        if worth.is_none() {
            return Err(failed(&format!("spot answer of a {side}")));
        }
    }
    Ok(counts)
}

/// What Meteora DAMM v1 has beyond the contract's operations: a quote
/// and what its amount is worth at the spot rate, each way, on the other
/// curve a pool can be of, a stable one, whose invariant and the balance
/// a swap leaves are found by Newton's method. The module's own case is
/// a constant product.
fn meteora_damm_v1(ops: &mut Vec<Op>) -> Result<(), String> {
    use dad_venue_meteora_damm_v1::MODULE;
    const NAME: &str = "meteora-damm-v1";
    let case = "meteora-damm-v1-stable";
    let chain = Rc::new(Chain::recorded(case)?);
    let clock = chain.clock();
    let pool = MODULE
        .open(&candidate(&MODULE, &chain)?, &*chain)
        .map_err(|refusal| format!("{case}: {refusal}"))?;
    let candidate = candidate(&MODULE, &chain)?;
    let worked = worked_out(&pool, &MODULE, &candidate, &chain)?;
    let pair = pool.pair();
    for (side, input) in [("buy", pair.quote.mint), ("sell", pair.base.mint)] {
        let (amount, quoted) = first_quoted(&*pool, &chain, input)?;
        let standing = Standing(&*chain);
        let hot = worked
            .quote(&query(&standing, &clock, input, amount, Mode::ExactIn))
            .map_err(|why| format!("{case}: {why}"))?;
        assert_eq!(hot.amount, quoted.amount);
        let warmed = Arc::clone(&worked);
        ops.push(
            Op::new(
                format!("{NAME}.quote.stable.{side}.worked"),
                format!("{case}: {amount} atoms in, the pool worked out"),
                move |accounts| {
                    black_box(
                        warmed
                            .quote(&query(
                                &Standing(accounts),
                                &clock,
                                input,
                                amount,
                                Mode::ExactIn,
                            ))
                            .expect("the worked stable quote"),
                    );
                },
            )
            .on(&chain),
        );
        {
            let pool = Arc::clone(&pool);
            ops.push(
                Op::new(
                    format!("{NAME}.quote.stable.{side}"),
                    format!("{case}: {amount} atoms in"),
                    move |accounts| {
                        black_box(
                            pool.quote(&query(accounts, &clock, input, amount, Mode::ExactIn))
                                .ok(),
                        );
                    },
                )
                .on(&chain),
            );
        }
        let pool = Arc::clone(&pool);
        ops.push(
            Op::new(
                format!("{NAME}.at_spot.stable.{side}"),
                format!("{case}: what {amount} atoms in are worth at the spot rate"),
                move |accounts| {
                    black_box(
                        pool.at_spot(&query(accounts, &clock, input, amount, Mode::ExactIn))
                            .ok(),
                    );
                },
            )
            .on(&chain),
        );
    }
    Ok(())
}

/// What Meteora DAMM v2 has beyond the contract's operations: a quote
/// each way on the other curve a pool can price on, a constant product.
/// The module's own case is a pool priced between two prices. Without a
/// dynamic fee such a quote computes no price; with one, the bins are
/// counted to the price the swap leaves, which is a square root. And,
/// token a in, a quote and what its amount is worth at the spot rate on a
/// constant product and on a pool whose token a is a mint that withholds
/// a part of a transfer: the module's case is between two mints that
/// withhold nothing, and reads no account.
fn meteora_damm_v2(ops: &mut Vec<Op>) -> Result<(), String> {
    use dad_venue_meteora_damm_v2::MODULE;
    const NAME: &str = "meteora-damm-v2";
    succeeded(ops, NAME, &MODULE, "meteora-damm-v2-both-token")?;
    for (kind, case) in [
        ("constant_product", "meteora-damm-v2-compounding"),
        (
            "constant_product_dynamic",
            "meteora-damm-v2-compounding-dynamic",
        ),
    ] {
        let chain = Rc::new(Chain::recorded(case)?);
        let clock = chain.clock();
        let pool = MODULE
            .open(&candidate(&MODULE, &chain)?, &*chain)
            .map_err(|refusal| format!("{case}: {refusal}"))?;
        let pair = pool.pair();
        for (side, input) in [("buy", pair.quote.mint), ("sell", pair.base.mint)] {
            let (amount, _) = first_quoted(&*pool, &chain, input)?;
            let pool = Arc::clone(&pool);
            ops.push(
                Op::new(
                    format!("{NAME}.quote.{kind}.{side}"),
                    format!("{case}: {amount} atoms in"),
                    move |accounts| {
                        black_box(
                            pool.quote(&query(accounts, &clock, input, amount, Mode::ExactIn))
                                .ok(),
                        );
                    },
                )
                .on(&chain),
            );
        }
    }
    for (kind, case) in [
        ("product", "meteora-damm-v2-compounding"),
        ("withheld", "meteora-damm-v2-transfer-fee"),
    ] {
        let chain = Rc::new(Chain::recorded(case)?);
        let clock = chain.clock();
        let pool = MODULE
            .open(&candidate(&MODULE, &chain)?, &*chain)
            .map_err(|refusal| format!("{case}: {refusal}"))?;
        // Token a goes in: the side the mint withholds on.
        let input = pool.pair().base.mint;
        let (amount, _) = first_quoted(&*pool, &chain, input)?;
        {
            let pool = Arc::clone(&pool);
            ops.push(
                Op::new(
                    format!("{NAME}.quote.{kind}"),
                    format!("{case}: {amount} atoms of token a in"),
                    move |accounts| {
                        black_box(
                            pool.quote(&query(accounts, &clock, input, amount, Mode::ExactIn))
                                .ok(),
                        );
                    },
                )
                .on(&chain),
            );
        }
        ops.push(
            Op::new(
                format!("{NAME}.at_spot.{kind}"),
                format!("{case}: what {amount} atoms of token a in are worth at the spot rate"),
                move |accounts| {
                    black_box(
                        pool.at_spot(&query(accounts, &clock, input, amount, Mode::ExactIn))
                            .ok(),
                    );
                },
            )
            .on(&chain),
        );
    }
    Ok(())
}

/// What Pump.fun has beyond the contract's operations: the curve's
/// address from its mint, a pinned buy, the curve after a swap, the two
/// other shapes of its leg, and the transaction around a buy.
fn pumpfun(ops: &mut Vec<Op>, registry: &Rc<Registry>, opened: Opened) -> Result<(), String> {
    use dad_venue_pumpfun::MODULE;
    const NAME: &str = "pumpfun";
    let Opened {
        chain,
        candidate,
        pool,
        buy: (spend, bought),
        buy_req,
    } = opened;
    let clock = chain.clock();
    let quote_mint = pool.pair().quote.mint;
    let mint = candidate
        .mint
        .ok_or("a curve is opened from its mint".to_string())?;

    ops.push(Op::new(
        format!("{NAME}.derive"),
        "a mint's curve",
        move |_| {
            black_box(MODULE.derive(&mint));
        },
    ));
    {
        let pool = Arc::clone(&pool);
        let tokens = bought.amount / 2;
        ops.push(
            Op::new(
                format!("{NAME}.quote.buy_exact_out"),
                format!("{tokens} atoms out"),
                move |accounts| {
                    black_box(
                        pool.quote(&query(accounts, &clock, quote_mint, tokens, Mode::ExactOut))
                            .ok(),
                    );
                },
            )
            .on(&chain),
        );
    }
    {
        let pool = Arc::clone(&pool);
        ops.push(
            Op::new(
                format!("{NAME}.quote_after.buy"),
                format!("{spend} atoms in, and the curve after it"),
                move |accounts| {
                    let after = pool.quote_after(&query(
                        accounts,
                        &clock,
                        quote_mint,
                        spend,
                        Mode::ExactIn,
                    ));
                    black_box(after.and_then(Result::ok));
                },
            )
            .on(&chain),
        );
    }
    transaction(ops, NAME, registry, &chain, &pool, buy_req)?;

    // The two other shapes of a leg: the instruction that names the
    // creator's vault, and a curve quoted in a token. Each with its route's
    // shape and build.
    for (side, case) in [
        ("buy_cashback", "pumpfun-cashback"),
        ("buy_token_quote", "pumpfun-token-quote"),
    ] {
        let chain = Rc::new(Chain::recorded(case)?);
        let clock = chain.clock();
        let pool = MODULE
            .open(&self::candidate(&MODULE, &chain)?, &*chain)
            .map_err(|refusal| format!("{case}: {refusal}"))?;
        let input = pool.pair().quote.mint;
        let (spend, bought) = first_quoted(&*pool, &chain, input)?;
        let req = request(&*pool, input, spend, &bought, Mode::ExactIn);
        let leg = pool
            .leg(&req, &*chain, &clock)
            .map_err(|decline| format!("{case}: {decline}"))?;
        let routed = step(&*pool, input, spend, &bought);
        crate::route::shaped_and_built(
            ops,
            NAME,
            side,
            case,
            &chain,
            &MODULE,
            &pool,
            routed,
            side == "buy",
        )?;
        warm_leg(ops, format!("{NAME}.leg.{side}.warm"), &chain, &pool, req)?;
        ops.push(
            Op::new(
                format!("{NAME}.leg.{side}"),
                format!(
                    "{case}: {} accounts named, {} token accounts",
                    leg.swap.accounts.len(),
                    leg.token_accounts.len()
                ),
                move |accounts| {
                    black_box(pool.leg(&req, accounts, &clock).ok());
                },
            )
            .on(&chain),
        );
    }
    Ok(())
}

/// How many of `read` are tick arrays the case holds.
fn arrays_among(chain: &Chain, read: &[Address]) -> usize {
    use dad_venue_raydium_clmm::accounts::TickArray;
    read.iter()
        .filter(|key| {
            chain
                .held(key)
                .is_some_and(|account| TickArray::decode(&account.data).is_some())
        })
        .count()
}

/// The turns of the walk an exact-in quote of `amount` makes.
fn turns_of(pool: &dyn Pool, chain: &Chain, input: Address, amount: u64) -> Option<u16> {
    let clock = chain.clock();
    pool.quote(&query(chain, &clock, input, amount, Mode::ExactIn))
        .ok()
        .and_then(|quoted| quoted.walk_steps)
}

/// **The smallest amount whose walk has `turns` turns or more**, up to
/// `most`, with the turns it has. A larger amount never walks less, so
/// the amount is found by halving.
fn amount_walking(
    pool: &dyn Pool,
    chain: &Chain,
    input: Address,
    turns: u16,
    most: u64,
) -> Option<(u64, u16)> {
    let walks = |amount: u64| turns_of(pool, chain, input, amount).is_some_and(|w| w >= turns);
    if !walks(most) {
        return None;
    }
    let (mut under, mut at) = (0u64, most);
    while at - under > 1 {
        let middle = under + (at - under) / 2;
        if walks(middle) {
            at = middle;
        } else {
            under = middle;
        }
    }
    Some((at, turns_of(pool, chain, input, at)?))
}

/// What Raydium CLMM has beyond the contract's operations: walks of one,
/// ten and fifty turns and the longest the case holds; the first quote of
/// a pool just opened and of a pool opened again, which show what the
/// kept addresses save; a leg that names few arrays, and the transaction
/// around it.
fn raydium_clmm(ops: &mut Vec<Op>, registry: &Rc<Registry>, opened: Opened) -> Result<(), String> {
    use dad_venue_raydium_clmm::accounts::TickArray;
    use dad_venue_raydium_clmm::{program, MODULE};
    const NAME: &str = "raydium-clmm";
    let Opened {
        chain,
        candidate,
        pool,
        ..
    } = opened;
    let clock = chain.clock();
    let key = candidate.pool;
    let pair = pool.pair();
    // Wrapped SOL in, where the pool has it.
    let input = if pair.has(&WRAPPED_SOL_MINT) {
        WRAPPED_SOL_MINT
    } else {
        pair.base.mint
    };
    let read_by = |amount: u64| -> Vec<Address> {
        let traced = Traced::new(&*chain);
        black_box(
            pool.quote(&query(&traced, &clock, input, amount, Mode::ExactIn))
                .ok(),
        );
        traced.into_read()
    };

    // The longest walk the case's arrays hold, found on a ladder from a
    // thousand atoms up, an eighth more at each rung.
    let (mut most, mut amount) = ((0u64, 0u16), 1_000u64);
    while amount < 10_000_000_000_000_000 {
        if let Some(turns) = turns_of(&*pool, &chain, input, amount) {
            if turns > most.1 {
                most = (amount, turns);
            }
        }
        amount += amount / 8 + 1;
    }
    let mut one_turn = None;
    let followed = followed(NAME, &*pool, &chain)?;
    for (walk, turns) in [("1", 1), ("10", 10), ("50", 50), ("most", most.1)] {
        let (amount, walked) = amount_walking(&*pool, &chain, input, turns, most.0)
            .filter(|(_, walked)| *walked == turns)
            .ok_or_else(|| format!("{NAME}: no amount walks {turns} turns"))?;
        let arrays = arrays_among(&chain, &read_by(amount));
        for (followed, pool) in [("", &pool), (".followed", &followed)] {
            let pool = Arc::clone(pool);
            ops.push(
                Op::new(
                    format!("{NAME}.quote.{walk}{followed}"),
                    format!("{amount} atoms in, {walked} turns, {arrays} arrays"),
                    move |accounts| {
                        black_box(
                            pool.quote(&query(accounts, &clock, input, amount, Mode::ExactIn))
                                .ok(),
                        );
                    },
                )
                .on(&chain),
            );
        }
        if turns == 1 {
            one_turn = Some((amount, arrays));
        }
    }
    let (amount, arrays) = one_turn.ok_or_else(|| format!("{NAME}: no walk of one turn"))?;

    // The address of one tick array, alone: the one the quote of one turn
    // comes to.
    {
        let read = read_by(amount);
        let (array, start_tick) = read
            .iter()
            .find_map(|key| {
                let account = chain.held(key)?;
                Some((*key, TickArray::decode(&account.data)?.start_tick))
            })
            .ok_or_else(|| format!("{NAME}: a quote that reads no array"))?;
        if program::tick_array(&key, start_tick) != Some(array) {
            return Err(format!("{NAME}: {array} is not the array of its tick"));
        }
        ops.push(Op::new(
            format!("{NAME}.derive.array"),
            format!("the address of the array at tick {start_tick}"),
            move |_| {
                black_box(program::tick_array(&key, start_tick));
            },
        ));
    }

    // The same quote of one turn where nothing is kept yet, and where what
    // was kept came with the pool.
    ops.push(
        Op::fresh(
            format!("{NAME}.quote.1.opened"),
            format!("{amount} atoms in, the first quote of a pool just opened"),
            move |accounts| {
                let pool = MODULE.open(&candidate, accounts).ok();
                Box::new(move |accounts: &dyn Accounts| {
                    black_box(pool.and_then(|pool| {
                        pool.quote(&query(accounts, &clock, input, amount, Mode::ExactIn))
                            .ok()
                    }));
                })
            },
        )
        .on(&chain),
    );
    {
        let pool = Arc::clone(&pool);
        ops.push(
            Op::fresh(
                format!("{NAME}.quote.1.reopened"),
                format!("{amount} atoms in, the first quote of a pool opened again"),
                move |accounts| {
                    let again = pool.reopen(accounts).and_then(Result::ok);
                    Box::new(move |accounts: &dyn Accounts| {
                        black_box(again.and_then(|pool| {
                            pool.quote(&query(accounts, &clock, input, amount, Mode::ExactIn))
                                .ok()
                        }));
                    })
                },
            )
            .on(&chain),
        );
    }

    // A leg that names the arrays its quote read and one more: what an
    // assembler that keeps a transaction short asks for.
    let quoted = pool
        .quote(&query(&*chain, &clock, input, amount, Mode::ExactIn))
        .map_err(|refusal| format!("{NAME}: {refusal}"))?;
    let narrow = LegReq {
        walk: Walk(u8::try_from(arrays + 1).unwrap_or(u8::MAX)),
        ..request(&*pool, input, amount, &quoted, Mode::ExactIn)
    };
    let leg = pool
        .leg(&narrow, &*chain, &clock)
        .map_err(|decline| format!("{NAME}: {decline}"))?;
    {
        let pool = Arc::clone(&pool);
        ops.push(
            Op::new(
                format!("{NAME}.leg.narrow"),
                format!(
                    "one turn, a walk of {} arrays: {} accounts named",
                    arrays + 1,
                    leg.swap.accounts.len()
                ),
                move |accounts| {
                    black_box(pool.leg(&narrow, accounts, &clock).ok());
                },
            )
            .on(&chain),
        );
    }
    warm_leg(
        ops,
        format!("{NAME}.leg.narrow.warm"),
        &chain,
        &followed,
        narrow,
    )?;
    reopened(ops, NAME, &chain, &followed);
    transaction(ops, NAME, registry, &chain, &pool, narrow)
}

/// **The pool as a follower holds it**: opened, its list read at the
/// widest walk each way (which keeps the addresses of its arrays), and
/// opened again, which works out the arrays its walks come to.
fn followed(name: &str, pool: &dyn Pool, chain: &Chain) -> Result<Arc<dyn Pool>, String> {
    let pair = pool.pair();
    for mint in [pair.base.mint, pair.quote.mint] {
        black_box(pool.reads(&mint, Walk::WIDEST, chain));
    }
    match pool.reopen(chain) {
        Some(Ok(again)) => Ok(again),
        _ => Err(format!("{name}: the pool does not open again")),
    }
}

/// A pool that is followed opened again at a write of its own account:
/// what it worked out of the arrays, whose accounts did not change, kept.
fn reopened(ops: &mut Vec<Op>, name: &str, chain: &Rc<Chain>, followed: &Arc<dyn Pool>) {
    let followed = Arc::clone(followed);
    ops.push(
        Op::new(
            format!("{name}.reopen.followed"),
            format!(
                "a pool followed again at a write of its account: {} bytes of its arrays kept",
                followed.prepared_bytes()
            ),
            move |accounts| {
                black_box(followed.reopen(accounts));
            },
        )
        .on(chain),
    );
}

/// What Orca Whirlpool has beyond the contract's operations: the buy and
/// the sale of a pool that is followed, whose walks read what it worked
/// out of its arrays, and the pool opened again at a write of its own
/// account.
fn orca_whirlpool(ops: &mut Vec<Op>, opened: Opened) -> Result<(), String> {
    const NAME: &str = "orca-whirlpool";
    let Opened {
        chain,
        pool,
        buy: (spend, bought),
        ..
    } = opened;
    let clock = chain.clock();
    let followed = followed(NAME, &*pool, &chain)?;
    let pair = pool.pair();
    for (side, input, amount) in [
        ("buy", pair.quote.mint, spend),
        ("sell", pair.base.mint, bought.amount),
    ] {
        let pool = Arc::clone(&followed);
        ops.push(
            Op::new(
                format!("{NAME}.quote.{side}.followed"),
                format!("{amount} atoms in, the pool followed"),
                move |accounts| {
                    black_box(
                        pool.quote(&query(accounts, &clock, input, amount, Mode::ExactIn))
                            .ok(),
                    );
                },
            )
            .on(&chain),
        );
    }
    reopened(ops, NAME, &chain, &followed);
    Ok(())
}

/// What Raydium CPMM has beyond the contract's operations: a pinned
/// swap, the transaction around a buy, and a quote and a leg of a pool
/// whose two mints, under Token-2022, each withhold a part of a transfer
/// and are read at every quote.
fn raydium_cpmm(ops: &mut Vec<Op>, registry: &Rc<Registry>, opened: Opened) -> Result<(), String> {
    use dad_venue_raydium_cpmm::MODULE;
    const NAME: &str = "raydium-cpmm";
    let Opened {
        chain,
        pool,
        buy: (_, bought),
        buy_req,
        ..
    } = opened;
    let clock = chain.clock();
    {
        let (pool, input) = (Arc::clone(&pool), pool.pair().quote.mint);
        let tokens = bought.amount / 2;
        ops.push(
            Op::new(
                format!("{NAME}.quote.buy_exact_out"),
                format!("{tokens} atoms out"),
                move |accounts| {
                    black_box(
                        pool.quote(&query(accounts, &clock, input, tokens, Mode::ExactOut))
                            .ok(),
                    );
                },
            )
            .on(&chain),
        );
    }
    succeeded(ops, NAME, &MODULE, "raydium-cpmm-trade-2500")?;
    transaction(ops, NAME, registry, &chain, &pool, buy_req)?;

    // Two mints that withhold.
    let chain = Rc::new(Chain::recorded("raydium-cpmm-transfer-fee-both")?);
    let clock = chain.clock();
    let candidate = candidate(&MODULE, &chain)?;
    let pool = MODULE
        .open(&candidate, &*chain)
        .map_err(|refusal| format!("{NAME}: {refusal}"))?;
    let input = pool.pair().quote.mint;
    let (amount, quoted) = first_quoted(&*pool, &chain, input)?;
    ops.push(
        Op::new(
            format!("{NAME}.open.withheld"),
            "a pool of two mints under Token-2022: each is read",
            move |accounts| {
                black_box(MODULE.open(&candidate, accounts).ok());
            },
        )
        .on(&chain),
    );
    {
        let pool = Arc::clone(&pool);
        ops.push(
            Op::new(
                format!("{NAME}.quote.withheld"),
                format!("{amount} atoms in, across two mints that withhold"),
                move |accounts| {
                    black_box(
                        pool.quote(&query(accounts, &clock, input, amount, Mode::ExactIn))
                            .ok(),
                    );
                },
            )
            .on(&chain),
        );
    }
    {
        let pool = Arc::clone(&pool);
        let tokens = quoted.amount / 2;
        ops.push(
            Op::new(
                format!("{NAME}.quote.withheld_exact_out"),
                format!("{tokens} atoms out, across two mints that withhold"),
                move |accounts| {
                    black_box(
                        pool.quote(&query(accounts, &clock, input, tokens, Mode::ExactOut))
                            .ok(),
                    );
                },
            )
            .on(&chain),
        );
    }
    {
        let req = request(&*pool, input, amount, &quoted, Mode::ExactIn);
        warm_leg(ops, format!("{NAME}.leg.withheld.warm"), &chain, &pool, req)?;
        ops.push(
            Op::new(
                format!("{NAME}.leg.withheld"),
                "the leg of that swap",
                move |accounts| {
                    black_box(pool.leg(&req, accounts, &clock).ok());
                },
            )
            .on(&chain),
        );
    }
    Ok(())
}

/// What does not belong to one venue: an address derived, and an account
/// read.
fn shared(ops: &mut Vec<Op>) -> Result<(), String> {
    let owners = wallets(256);
    {
        let owners = owners.clone();
        let mut next = 0usize;
        ops.push(Op::new(
            "pda.find",
            "an associated token account, over 256 wallets",
            move |_| {
                next = (next + 1) % owners.len();
                black_box(pda::ata(&owners[next], &TOKEN_PROGRAM, &WRAPPED_SOL_MINT));
            },
        ));
    }
    {
        let with_bump: Vec<(Address, [u8; 1])> = owners
            .iter()
            .filter_map(|owner| {
                pda::ata_with_bump(owner, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT)
                    .map(|(_, bump)| (*owner, [bump]))
            })
            .collect();
        if with_bump.is_empty() {
            return Err("no wallet has an associated token account".to_string());
        }
        let mut next = 0usize;
        ops.push(Op::new(
            "pda.create",
            "the same accounts with the bump known: one hash, one curve test",
            move |_| {
                next = (next + 1) % with_bump.len();
                let (owner, bump) = &with_bump[next];
                let seeds: [&[u8]; 4] = [
                    owner.as_ref(),
                    TOKEN_PROGRAM.as_ref(),
                    WRAPPED_SOL_MINT.as_ref(),
                    bump,
                ];
                black_box(pda::create(&seeds, &ASSOCIATED_TOKEN_PROGRAM));
            },
        ));
    }
    {
        let chain = Rc::new(Chain::recorded("raydium-clmm-sol-usdc")?);
        let keys = chain.keys();
        let mut next = 0usize;
        ops.push(
            Op::new(
                "account.read",
                format!(
                    "one of {} accounts in a hash map of the standard library",
                    keys.len()
                ),
                move |accounts| {
                    next = (next + 1) % keys.len();
                    black_box(accounts.get(&keys[next]));
                },
            )
            .on(&chain),
        );
    }
    Ok(())
}

/// **The pools a launch curve's migration makes of a coin**, as `venue`
/// names them (`Venue::successors`): the coin of the pool of wrapped SOL
/// `case` records.
fn succeeded(
    ops: &mut Vec<Op>,
    name: &str,
    venue: &'static dyn Venue,
    case: &str,
) -> Result<(), String> {
    let chain = Chain::recorded(case)?;
    let pool = venue
        .open(&candidate(venue, &chain)?, &chain)
        .map_err(|refusal| format!("{case}: {refusal}"))?;
    let coin = pool.pair().other(&WRAPPED_SOL_MINT).map(|side| side.mint);
    let coin = coin.ok_or(format!("{case}: no pool of wrapped SOL"))?;
    ops.push(Op::new(
        format!("{name}.successors"),
        format!("{case}: the pools a migration makes of its coin"),
        move |_| {
            black_box(venue.successors(&coin));
        },
    ));
    Ok(())
}

/// **What a request derives of a coin the router never looked at**: the
/// pools of one coin on every module of the build, each module asked
/// once, as the index derives them before it reads any account
/// (`dad_index::Index::look`). Each candidate is an address derived, and
/// an account to read where the store does not hold it. And the second
/// tier, the pools a curve of the coin migrates into, which a request
/// derives only where the coin has no pool that trades.
fn derivation(ops: &mut Vec<Op>, registry: &Rc<Registry>) {
    let every = Rc::clone(registry);
    let registry = Rc::clone(registry);
    let coin = Address::new_from_array([0xC0; 32]);
    ops.push(Op::new(
        "registry.derive",
        format!(
            "a coin's pools on each of the {} modules",
            registry.venues().len()
        ),
        move |_| {
            for venue in registry.venues() {
                black_box(venue.derive(&coin));
            }
        },
    ));
    ops.push(Op::new(
        "registry.successors",
        format!(
            "the pools a curve of a coin migrates into, on each of the {} modules",
            every.venues().len()
        ),
        move |_| {
            for venue in every.venues() {
                black_box(venue.successors(&coin));
            }
        },
    ));
}

/// **Every operation**, in the order of a request: what is shared, then
/// each module from its account to its transaction.
pub fn all() -> Result<Vec<Op>, String> {
    let modules = modules();
    let registry =
        Registry::new(modules.iter().map(|module| module.venue)).map_err(|e| e.to_string())?;
    let registry = Rc::new(registry);
    let mut ops = Vec::new();
    shared(&mut ops)?;
    derivation(&mut ops, &registry);
    for listed in &modules {
        let opened = module(&mut ops, listed)?;
        // What a module has beyond the contract's operations.
        match listed.name {
            "meteora-damm-v1" => meteora_damm_v1(&mut ops)?,
            "meteora-damm-v2" => meteora_damm_v2(&mut ops)?,
            "pumpfun" => pumpfun(&mut ops, &registry, opened)?,
            "orca-whirlpool" => orca_whirlpool(&mut ops, opened)?,
            "raydium-clmm" => raydium_clmm(&mut ops, &registry, opened)?,
            "raydium-cpmm" => raydium_cpmm(&mut ops, &registry, opened)?,
            _ => {}
        }
    }
    Ok(ops)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Why there is no transaction around a leg is said as it is.** A
    /// leg that names more token accounts than the measurement keeps is
    /// not one whose account has no address: on the first module's leg,
    /// as it is and with its first token account named until there are
    /// more than are kept.
    #[test]
    fn a_leg_with_more_token_accounts_than_are_kept_is_said_so() {
        let Module { venue, case, .. } = modules()[0];
        let chain = Chain::recorded(case).unwrap();
        let pool = venue
            .open(&candidate(venue, &chain).unwrap(), &chain)
            .unwrap();
        let input = pool.pair().quote.mint;
        let (spend, quoted) = first_quoted(&*pool, &chain, input).unwrap();
        let req = request(&*pool, input, spend, &quoted, Mode::ExactIn);
        let mut leg = pool.leg(&req, &chain, &chain.clock()).unwrap();
        let (_, creations) = around(&chain, &leg, None).unwrap();
        assert_eq!(creations.as_slice().len(), leg.token_accounts.len());
        let first = leg.token_accounts[0];
        leg.token_accounts.resize(CREATIONS_MOST, first);
        assert_eq!(
            around(&chain, &leg, None).unwrap().1.as_slice().len(),
            CREATIONS_MOST
        );
        leg.token_accounts.push(first);
        assert_eq!(
            around(&chain, &leg, None).err(),
            Some("the leg names more token accounts than the measurement keeps")
        );
    }
}
