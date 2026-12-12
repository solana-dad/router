//! **What a build costs**: `dad_assembler::build` on routes of the kit's
//! made-up pools, through the `swap` program, written as a version 1
//! transaction with its bytes, its buffers kept across builds as a
//! serving thread keeps them; and what a route's shape costs
//! (`dad_assembler::shape`), its legs built or kept.
//!
//! The routes go from coin A to B, C and D, one pool a step, every mint
//! of the token program: one, two and three steps with the trader's
//! accounts known to be there (what a client that sends them says), the
//! form a trade between two coins the wallet holds takes. Beside them: one
//! step from wrapped SOL with nothing known of the wallet, which creates
//! both accounts, wraps and closes; a split of A to B on two pools; two
//! steps for a wallet the thread never built for; and a pair's build, A
//! to D searched on the pools with each route it serves shaped as a
//! router asks it, then built for the trader whose accounts are said.
//!
//! A leg of the kit derives the wallet's two token accounts, as a module
//! does until its caller hands it the addresses it remembers: those
//! derivations are the leg's, counted here, and every other is the
//! build's.

use std::cell::RefCell;
use std::hint::black_box;
use std::rc::Rc;
use std::sync::Arc;

use dad_assembler::{
    build, shape, shape_with, BuildScratch, Buildability, Built, Declined, Deploy, Fact, LegShape,
    LegShapes, NoFacts, NoneKept, Planned, PlannedStep, Priority, Request, Shape, ShapeRequest,
    WalletFacts,
};
use dad_search::guard::Limits;
use dad_search::market::memory::MemoryMarket;
use dad_search::market::{Market as _, Pinned};
use dad_search::route::{quote, Answer, Ask, Scratch, Step, VenueSet};
use dad_testkit::accounts::{address, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_VAULTS};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_tx::wire::Version;
use dad_venue::{Accounts, Address, Candidate, LegReq, Mode, Pool, Query, Registry, Venue, Walk};
use dad_wire::admin::Params;
use dad_wire::config::{ConfigMut, CANONICAL_T22_DENIED, CONFIG_LEN};
use dad_wire::consts::PROGRAM_ID;

use crate::ops::Op;

/// The wallet that trades, pays and receives.
pub const TRADER: Address = address("build perf trader");

/// The lamports of rent a byte, as the chain has them.
const RENT: u64 = 6_960;

/// The coins of the routes.
pub fn coins() -> [Address; 4] {
    [
        address("build perf coin a"),
        address("build perf coin b"),
        address("build perf coin c"),
        address("build perf coin d"),
    ]
}

/// **A deploy whose config has a row for the kit's pools**, as its admin
/// writes it from the module's own row.
pub fn deploy() -> Deploy {
    let (config, bump) = dad_wire::pda::config_pda(&PROGRAM_ID);
    let mut data = vec![0u8; CONFIG_LEN];
    let mut written = ConfigMut::new(&mut data).expect("a config's length");
    written.init(&address("build perf admin").to_bytes(), bump);
    written.set_params(&Params {
        fee_authority: address("build perf admin").to_bytes(),
        max_fee_bps: 1_000,
        max_slack_bps: 10_000,
        flags: 0,
        t22_denied_ext: CANONICAL_T22_DENIED,
    });
    let row = KIT_VAULTS
        .row()
        .of(KIT_VAULTS.info())
        .expect("the kit's row");
    assert!(written.set_row(0, &row.encode()));
    written.set_n_slots(1);
    Deploy {
        program: Address::new_from_array(PROGRAM_ID),
        config: Address::new_from_array(config),
        config_data: data,
        program_bytes: 80_040,
    }
}

/// **The pools**: A to B, B to C and C to D in a row, a second A to B,
/// and A against wrapped SOL; the chain they are held on.
pub struct Market {
    pub chain: Chain,
    /// A to B, B to C, C to D.
    pub row: Vec<Arc<dyn Pool>>,
    pub second: Arc<dyn Pool>,
    pub wrapped: Arc<dyn Pool>,
}

pub fn market() -> Market {
    let [a, b, c, d] = coins();
    let mut chain = Chain::new();
    let mut open = |name: &str, base, quote| {
        let spec = VaultsSpec::new(
            address(name),
            base,
            quote,
            [4_000_000_000_000, 1_000_000_000_000],
        );
        spec.put(&mut chain);
        KIT_VAULTS.open(&spec.candidate(), &chain).expect("opens")
    };
    let row = vec![
        open("build perf pool a b", b, a),
        open("build perf pool b c", c, b),
        open("build perf pool c d", d, c),
    ];
    let second = open("build perf pool a b two", b, a);
    let wrapped = open("build perf pool a sol", a, WRAPPED_SOL_MINT);
    Market {
        chain,
        row,
        second,
        wrapped,
    }
}

/// The steps of the route through `pools` from `input`, priced exact in
/// for `amount`.
pub fn steps(chain: &Chain, pools: &[Arc<dyn Pool>], input: Address, amount: u64) -> Vec<Step> {
    let (mut input, mut amount) = (input, amount);
    let mut out = Vec::new();
    for pool in pools {
        let quoted = pool
            .quote(&Query {
                accounts: chain,
                clock: &CLOCK,
                input,
                amount,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
            .expect("quotes");
        let output = pool.pair().other(&input).expect("its pair").mint;
        out.push(Step {
            pool: pool.key(),
            input,
            output,
            amount_in: amount,
            amount_out: quoted.amount,
            fee_amount: quoted.fee_amount,
            fee_mint: quoted.fee_mint,
            walk: Walk::WIDEST,
            walk_steps: quoted.walk_steps,
            ..Step::default()
        });
        (input, amount) = (output, quoted.amount);
    }
    out
}

/// **A route measured**: its pools and its steps.
pub type Routed = (Vec<Arc<dyn Pool>>, Vec<Step>);

/// **A case measured**: its name, what it is, its routes, and whether the
/// trader's accounts are known.
pub type Case = (&'static str, &'static str, Vec<Routed>, bool);

/// What a request knows of the trader's accounts: each one is there, as
/// a client that sends them says.
pub struct Known;

impl WalletFacts for Known {
    fn fact(&self, _account: &Address) -> Fact {
        Fact::Exists
    }
}

/// The request of a build: the trader pays and receives, 50 basis points,
/// a priority fee, version 1 with its bytes.
pub fn request<'a>(deploy: &'a Deploy, wallet: &'a dyn WalletFacts) -> Request<'a> {
    Request {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        min_profit: None,
        fee: None,
        tip: None,
        priority: Priority::Total(10_000),
        wrap_sol: true,
        version: Version::V1,
        deploy,
        images: &[],
        blockhash: Some([7; 32]),
        wallet,
        clock: &CLOCK,
        rent: RENT,
    }
}

/// The request of a shape: the same, before a wallet is known.
pub fn shape_request(deploy: &Deploy) -> ShapeRequest<'_> {
    ShapeRequest {
        mode: Mode::ExactIn,
        slippage_bps: 50,
        fee: None,
        tip: false,
        another_recipient: false,
        wrap_sol: true,
        version: Version::V1,
        deploy,
        reserve_keys: 0,
        clock: &CLOCK,
    }
}

/// The routes of `pools` and `steps`, one a pair.
fn planned<'a>(accounts: &'a dyn Accounts, routes: &'a [Routed]) -> Vec<Vec<PlannedStep<'a>>> {
    routes
        .iter()
        .map(|(pools, steps)| {
            pools
                .iter()
                .zip(steps)
                .map(|(pool, step)| PlannedStep {
                    pool: &**pool,
                    accounts,
                    step,
                })
                .collect()
        })
        .collect()
}

/// One build of `routes`.
pub fn built(
    chain: &Chain,
    routes: &[Routed],
    req: &Request<'_>,
    scratch: &mut BuildScratch,
) -> Result<Built, Declined> {
    let planned = planned(chain, routes);
    let routes: Vec<Planned<'_>> = planned
        .iter()
        .map(|steps| Planned {
            steps,
            share_bps: 5_000,
        })
        .collect();
    build(&routes, req, scratch)
}

/// One shape of `routes`, its legs kept where `kept` keeps them.
pub fn shaped(
    chain: &Chain,
    routes: &[Routed],
    req: &ShapeRequest<'_>,
    kept: Option<(&dyn LegShapes, &mut BuildScratch)>,
) -> Result<Shape, Declined> {
    let planned = planned(chain, routes);
    let routes: Vec<Planned<'_>> = planned
        .iter()
        .map(|steps| Planned {
            steps,
            share_bps: 5_000,
        })
        .collect();
    match kept {
        Some((kept, scratch)) => shape_with(&routes, req, kept, scratch),
        None => shape(&routes, req),
    }
}

/// **The legs a caller keeps**, one a step, built once for the made-up
/// wallets.
pub struct Kept(pub Vec<(Address, LegShape)>);

impl LegShapes for Kept {
    fn kept(&self, planned: &PlannedStep<'_>, _req: &LegReq) -> Option<&LegShape> {
        self.0
            .iter()
            .find(|(pool, _)| *pool == planned.step.pool)
            .map(|(_, shape)| shape)
    }
}

/// The legs of `routes` kept, as a shape asks them.
pub fn kept(chain: &Chain, routes: &[Routed], deploy: &Deploy) -> Kept {
    let req = dad_assembler::made_up(&shape_request(deploy));
    let mut out = Vec::new();
    for (pools, steps) in routes {
        for (at, (pool, step)) in pools.iter().zip(steps).enumerate() {
            let leg_req = LegReq {
                trader: req.trader,
                recipient: if at + 1 == steps.len() {
                    req.recipient
                } else {
                    req.trader
                },
                payer: req.payer,
                input: step.input,
                output: step.output,
                amount_in: step.amount_in,
                amount_out: step.amount_out,
                slippage_bps: req.slippage_bps,
                mode: Mode::ExactIn,
                walk_steps: step.walk_steps,
                walk: step.walk,
            };
            let shape = LegShape::of(&**pool, chain, &leg_req, &CLOCK).expect("a leg");
            out.push((step.pool, shape));
        }
    }
    Kept(out)
}

/// The leg a build asks of a step's module, for the trader.
fn leg_request(step: &Step, _last: bool) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input: step.input,
        output: step.output,
        amount_in: step.amount_in,
        amount_out: step.amount_out,
        slippage_bps: 50,
        mode: Mode::ExactIn,
        walk_steps: step.walk_steps,
        walk: step.walk,
    }
}

/// **The cases measured**, each with its name, what it is, its routes and
/// whether the trader's accounts are known.
pub fn cases(m: &Market) -> Vec<Case> {
    let [a, ..] = coins();
    let amount = 1_000_000_000;
    let mut out = Vec::new();
    for (n, name) in [
        (1, "build.one-step"),
        (2, "build.two-steps"),
        (3, "build.three-steps"),
    ] {
        let pools = m.row[..n].to_vec();
        let steps = steps(&m.chain, &pools, a, amount);
        out.push((
            name,
            "coin to coin, the accounts known, version 1 and base64",
            vec![(pools, steps)],
            true,
        ));
    }
    let pools = vec![Arc::clone(&m.wrapped)];
    let wrapped = steps(&m.chain, &pools, WRAPPED_SOL_MINT, amount);
    out.push((
        "build.one-step.wrapped",
        "from wrapped SOL, nothing known: two creations, the wrap, a close",
        vec![(pools, wrapped)],
        false,
    ));
    let one = vec![Arc::clone(&m.row[0])];
    let two = vec![Arc::clone(&m.second)];
    let split = vec![
        (one.clone(), steps(&m.chain, &one, a, amount * 3 / 5)),
        (two.clone(), steps(&m.chain, &two, a, amount * 2 / 5)),
    ];
    out.push((
        "build.split",
        "A to B on two pools, the accounts known",
        split,
        true,
    ));
    out
}

/// **A market of the pools**, as a search holds it.
fn searched(m: &Market) -> Result<MemoryMarket, String> {
    let registry = Registry::new([&KIT_VAULTS as &'static dyn Venue]).map_err(|e| e.to_string())?;
    let mut market = MemoryMarket::new(&registry, Arc::new(m.chain.clone()));
    market.set_clock(Some(CLOCK));
    market.set_head(100);
    for pool in m.row.iter().chain([&m.second, &m.wrapped]) {
        market
            .open(Candidate::account(pool.key()))
            .map_err(|refusal| refusal.to_string())?;
    }
    Ok(market)
}

/// The ask of a pair build: A to D, three steps at most.
fn pair_ask() -> Ask {
    let [a, _, _, d] = coins();
    Ask {
        input: a,
        output: d,
        amount: 1_000_000_000,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 3,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    }
}

/// **A pair built**: the search's answer to `ask` on `market`, every
/// route it serves shaped by the assembler as a router asks it
/// (`Buildability`, the thread's buffers), and the answer built for the
/// trader, its accounts said to be there (`userAccounts`).
fn pair_built(
    market: &MemoryMarket,
    deploy: &Deploy,
    ask: &Ask,
    scratch: &RefCell<BuildScratch>,
    search: &mut Scratch,
) -> Result<Built, String> {
    let shaped = ShapeRequest {
        mode: ask.mode,
        slippage_bps: ask.slippage_bps,
        ..shape_request(deploy)
    };
    let builds = Buildability {
        market,
        request: shaped,
        kept: &NoneKept,
        scratch,
    };
    let answer: Answer = quote(market, &builds, ask, None, search)
        .map_err(|no| format!("the pair is not served: {no:?}"))?;
    let mut pins = [const { None }; 2 * dad_assembler::MAX_STEPS];
    for (slot, step) in pins
        .iter_mut()
        .zip(answer.routes.iter().flat_map(|route| route.steps.iter()))
    {
        *slot = Some(
            market
                .pool(step.pool_id)
                .ok_or_else(|| "a pool of the route".to_string())?,
        );
    }
    let mut held = pins.iter().flatten().map(Pinned::held);
    Planned::with_routes(
        &answer.routes,
        || held.next().map(|h| (h.pool, h.accounts)),
        |routes| build(routes, &request(deploy, &Known), &mut scratch.borrow_mut()),
    )
    .map_err(|why| why.to_string())
}

/// Adds the build's operations and the shape's.
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    let m = market();
    let chain = Arc::new(m.chain.clone());
    let deploy = Arc::new(deploy());
    for (name, what, routes, known) in cases(&m) {
        let (chain, deploy) = (Arc::clone(&chain), Arc::clone(&deploy));
        let wallet: &'static dyn WalletFacts = if known { &Known } else { &NoFacts };
        let mut scratch = BuildScratch::new();
        built(&chain, &routes, &request(&deploy, wallet), &mut scratch)
            .map_err(|why| format!("{name}: {why}"))?;
        ops.push(Op::new(name, what, move |_| {
            let req = request(&deploy, wallet);
            let made = built(&chain, &routes, &req, &mut scratch).expect("the warm build");
            black_box(dad_tx::wire::base64(
                made.transaction.as_deref().expect("v1 bytes"),
            ));
        }));
    }
    // The legs of the routes alone, as the build asks their modules: what
    // of a build is the modules' own.
    for (n, name) in [
        (1, "build.legs.one-step"),
        (2, "build.legs.two-steps"),
        (3, "build.legs.three-steps"),
    ] {
        let pools = m.row[..n].to_vec();
        let steps = steps(&m.chain, &pools, coins()[0], 1_000_000);
        let chain = Arc::clone(&chain);
        ops.push(Op::new(
            name,
            format!("the {n} legs of the route of {n} steps, built by their module"),
            move |_| {
                for (at, (pool, step)) in pools.iter().zip(&steps).enumerate() {
                    let req = leg_request(step, at + 1 == steps.len());
                    let _ = black_box(pool.leg(&req, &*chain, &CLOCK));
                }
            },
        ));
    }
    let [a, ..] = coins();
    // Two steps for a wallet the thread never built for: its three
    // accounts derived once each, though its legs name four, and the
    // `swap` instruction and its gates name them again.
    {
        let pools = m.row[..2].to_vec();
        let routes = vec![(pools.clone(), steps(&m.chain, &pools, a, 1_000_000_000))];
        let (chain, deploy) = (Arc::clone(&chain), Arc::clone(&deploy));
        let scratch = Rc::new(RefCell::new(BuildScratch::new()));
        let mut made = 0u32;
        ops.push(Op::fresh(
            "build.two-steps.new-wallet",
            "coin to coin, the accounts known, for a wallet the thread never built for",
            move |_| {
                made += 1;
                let trader = address(&format!("build perf wallet {made}"));
                let (chain, deploy, routes, scratch) = (
                    Arc::clone(&chain),
                    Arc::clone(&deploy),
                    routes.clone(),
                    Rc::clone(&scratch),
                );
                Box::new(move |_| {
                    let req = Request {
                        trader,
                        recipient: trader,
                        payer: trader,
                        ..request(&deploy, &Known)
                    };
                    let _ = black_box(built(&chain, &routes, &req, &mut scratch.borrow_mut()));
                })
            },
        ));
    }
    // A pair's build with the trader's accounts said: the search through
    // the shape, and the build.
    {
        let market = searched(&m)?;
        let deploy = Arc::clone(&deploy);
        let ask = pair_ask();
        let scratch = RefCell::new(BuildScratch::new());
        let mut search = Scratch::new();
        let built = pair_built(&market, &deploy, &ask, &scratch, &mut search)
            .map_err(|why| format!("build.pair: {why}"))?;
        ops.push(Op::new(
            "build.pair",
            format!(
                "A to D searched on the pools, each route served shaped, and built with the \
                 trader's accounts said: {} instructions",
                built.instructions.len()
            ),
            move |_| {
                let _ = black_box(pair_built(&market, &deploy, &ask, &scratch, &mut search));
            },
        ));
    }
    let pools = m.row[..1].to_vec();
    let routes = vec![(pools.clone(), steps(&m.chain, &pools, a, 1_000_000_000))];
    let kept = kept(&m.chain, &routes, &deploy);
    shaped(&chain, &routes, &shape_request(&deploy), None)
        .map_err(|why| format!("shape: {why}"))?;
    {
        let (chain, deploy, routes) = (Arc::clone(&chain), Arc::clone(&deploy), routes.clone());
        ops.push(Op::new(
            "shape.one-step",
            "coin to coin, its leg built",
            move |_| {
                let _ = black_box(shaped(&chain, &routes, &shape_request(&deploy), None));
            },
        ));
    }
    let mut scratch = BuildScratch::new();
    ops.push(Op::new(
        "shape.one-step.kept",
        "coin to coin, its leg kept, its buffers grown",
        move |_| {
            let _ = black_box(shaped(
                &chain,
                &routes,
                &shape_request(&deploy),
                Some((&kept, &mut scratch)),
            ));
        },
    ));
    Ok(())
}
