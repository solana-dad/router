//! **What a route costs is what its build is**, on the kit's made-up
//! venues: the shape of a route ([`shape`]) and the build of the same
//! route for the same made-up wallets, nothing known of their accounts,
//! name the same keys, declare the same compute, load the same bytes and
//! are as long on the wire, and an exact-out route spends by the same
//! rule; where the build declines, the shape declines with the same word.
//! And a search that asks the shape serves only routes that build.

use std::cell::RefCell;
use std::sync::Arc;

use dad_assembler::{
    build, shape, shape_with, BuildScratch, BuildShape, Buildability, Built, Declined, Deploy, Fee,
    Form, LegShape, LegShapes, NoFacts, NoneKept, Planned, PlannedStep, Priority, Request, Shape,
    ShapeRequest, Tip, RECIPIENT, TIP, WALLET,
};
use dad_search::guard::Limits;
use dad_search::market::memory::MemoryMarket;
use dad_search::market::{Market, Pinned};
use dad_search::route::{quote, Answer, Ask, Buildable, NoAnswer, Route, Scratch, Step, VenueSet};
use dad_testkit::accounts::{address, Chain, Mint};
use dad_testkit::curve::CurveSpec;
use dad_testkit::vaults::{KitVaults, VaultsSpec};
use dad_testkit::walk::WalkSpec;
use dad_testkit::{standing, CLOCK, KIT_CURVE, KIT_JUDGES, KIT_VAULTS, KIT_WALK};
use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_tx::exact_out::Head;
use dad_tx::wire::Version;
use dad_venue::{Address, Decline, LegReq, Mode, Pool, Query, Registry, Venue, Walk};
use dad_wire::admin::Params;
use dad_wire::config::{ConfigMut, CANONICAL_T22_DENIED, CONFIG_LEN};
use dad_wire::consts::PROGRAM_ID;

const S: Address = WRAPPED_SOL_MINT;
const X: Address = address("shape coin x");
const Y: Address = address("shape coin y");
/// A coin of Token-2022 whose transfers withhold a fee.
const F: Address = address("shape coin f, withholds");
/// A coin sold on a launch curve for native SOL.
const C: Address = address("shape coin c, on a curve");
const INTEGRATOR: Address = address("shape integrator");

/// A deploy whose config has a row for each of `venues`.
fn deploy(venues: &[&dyn Venue]) -> Deploy {
    let (config, bump) = dad_wire::pda::config_pda(&PROGRAM_ID);
    let mut data = vec![0u8; CONFIG_LEN];
    let mut written = ConfigMut::new(&mut data).unwrap();
    written.init(&address("admin").to_bytes(), bump);
    written.set_params(&Params {
        fee_authority: address("admin").to_bytes(),
        max_fee_bps: 1_000,
        max_slack_bps: 10_000,
        flags: 0,
        t22_denied_ext: CANONICAL_T22_DENIED,
    });
    for (slot, venue) in venues.iter().enumerate() {
        let row = venue.row().of(venue.info()).unwrap();
        assert!(written.set_row(slot, &row.encode()));
    }
    written.set_n_slots(venues.len() as u16);
    Deploy {
        program: Address::new_from_array(PROGRAM_ID),
        config: Address::new_from_array(config),
        config_data: data,
        program_bytes: 80_040,
    }
}

/// **The made-up corpus**: pools of the three kit venues on one chain,
/// each by a name.
struct Corpus {
    chain: Chain,
    pools: Vec<(&'static str, Arc<dyn Pool>)>,
}

impl Corpus {
    fn pool(&self, name: &str) -> &dyn Pool {
        &*self
            .pools
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("no pool {name}"))
            .1
    }
}

fn corpus() -> Corpus {
    corpus_on(&KIT_VAULTS)
}

/// The corpus, its pools of vaults opened by `module`.
fn corpus_on(module: &KitVaults) -> Corpus {
    let mut chain = Chain::new();
    chain.put(F, Mint::spl(6).with_fee(70, 1_000_000_000).account());
    let e12 = 1_000_000_000_000u64;
    let mut pools: Vec<(&'static str, Arc<dyn Pool>)> = Vec::new();
    let mut vaults = |chain: &mut Chain, name: &'static str, base, quote, held, program| {
        let spec =
            VaultsSpec::new(address(name), base, quote, held).programs(program, TOKEN_PROGRAM);
        spec.put(chain);
        pools.push((name, module.open(&spec.candidate(), &*chain).unwrap()));
    };
    vaults(&mut chain, "x/s", X, S, [4 * e12, e12], TOKEN_PROGRAM);
    vaults(&mut chain, "x/s two", X, S, [3 * e12, e12], TOKEN_PROGRAM);
    vaults(&mut chain, "y/x", Y, X, [2 * e12, 3 * e12], TOKEN_PROGRAM);
    vaults(&mut chain, "y/s", Y, S, [2 * e12, e12], TOKEN_PROGRAM);
    vaults(&mut chain, "f/s", F, S, [2 * e12, e12], TOKEN_2022_PROGRAM);
    vaults(&mut chain, "c/x", C, X, [2 * e12, 3 * e12], TOKEN_PROGRAM);
    let walk = WalkSpec::new(address("x/s walk"), X, S);
    walk.put(&mut chain);
    pools.push((
        "x/s walk",
        KIT_WALK.open(&walk.candidate(), &chain).unwrap(),
    ));
    let curve = CurveSpec::new(C);
    curve.put(&mut chain);
    pools.push((
        "c curve",
        KIT_CURVE.open(&curve.candidate(), &chain).unwrap(),
    ));
    Corpus { chain, pools }
}

/// The steps of a route through `pools` from `input`, each priced exact
/// in on what its pool pays for what the one before paid.
fn priced(c: &Corpus, pools: &[&str], input: Address, amount: u64) -> Vec<Step> {
    let (mut input, mut amount) = (input, amount);
    let mut steps = Vec::new();
    for name in pools {
        let pool = c.pool(name);
        let quoted = pool
            .quote(&Query {
                accounts: &c.chain,
                clock: &CLOCK,
                input,
                amount,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
            .unwrap_or_else(|why| panic!("{name}: {why:?}"));
        let output = pool.pair().other(&input).unwrap().mint;
        steps.push(Step {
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
    steps
}

/// A route of the corpus: its pools, the mint it starts from, its amount.
type Plan = (&'static [&'static str], Address, u64);

const ROUTES: [&[Plan]; 12] = [
    &[(&["x/s"], S, 1_000_000_000)],
    &[(&["x/s", "y/x"], S, 1_000_000_000)],
    &[(&["x/s", "y/x", "y/s"], S, 1_000_000_000)],
    &[(&["x/s", "y/x", "y/s", "x/s two"], S, 1_000_000_000)],
    &[(&["x/s walk"], S, 30_000_000_000)],
    &[(&["x/s walk", "y/x"], S, 30_000_000_000)],
    &[(&["f/s"], S, 1_000_000_000)],
    &[(&["x/s", "f/s"], X, 1_000_000_000)],
    &[(&["c curve"], S, 1_000_000_000)],
    &[(&["c curve", "c/x"], S, 1_000_000_000)],
    &[(&["x/s"], S, 600_000_000), (&["x/s two"], S, 400_000_000)],
    &[
        (&["x/s"], S, 600_000_000),
        (&["y/s", "y/x"], S, 400_000_000),
    ],
];

/// What a case asks beside its route.
#[derive(Debug, Clone, Copy)]
struct Asked {
    mode: Mode,
    fee: Option<(u16, bool)>,
    tip: bool,
    another: bool,
    wrap: bool,
    version: Version,
}

fn every_ask() -> Vec<Asked> {
    let mut out = Vec::new();
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        for fee in [None, Some((30, true)), Some((30, false))] {
            for tip in [false, true] {
                for another in [false, true] {
                    for wrap in [true, false] {
                        for version in [Version::V1, Version::V0] {
                            out.push(Asked {
                                mode,
                                fee,
                                tip,
                                another,
                                wrap,
                                version,
                            });
                        }
                    }
                }
            }
        }
    }
    out
}

fn shape_request<'a>(asked: &Asked, deploy: &'a Deploy) -> ShapeRequest<'a> {
    ShapeRequest {
        mode: asked.mode,
        slippage_bps: 50,
        fee: asked.fee.map(|(bps, on_input)| Fee {
            wallet: INTEGRATOR,
            bps,
            on_input,
            priced: None,
        }),
        tip: asked.tip,
        another_recipient: asked.another,
        wrap_sol: asked.wrap,
        version: asked.version,
        deploy,
        reserve_keys: 0,
        clock: &CLOCK,
    }
}

/// **The build a shape stands for**, written here from the request and
/// not from the shape's own: the made-up wallets, nothing known of their
/// accounts, a priority fee, the tip and the fee where asked, the bytes.
fn build_request<'a>(asked: &Asked, deploy: &'a Deploy) -> Request<'a> {
    Request {
        trader: WALLET,
        recipient: if asked.another { RECIPIENT } else { WALLET },
        payer: WALLET,
        mode: asked.mode,
        slippage_bps: 50,
        min_profit: None,
        fee: asked.fee.map(|(bps, on_input)| Fee {
            wallet: INTEGRATOR,
            bps,
            on_input,
            priced: None,
        }),
        tip: asked.tip.then_some(Tip {
            to: TIP,
            lamports: 1,
        }),
        priority: Priority::Total(1),
        wrap_sol: asked.wrap,
        version: asked.version,
        deploy,
        images: &[],
        blockhash: Some([7; 32]),
        wallet: &NoFacts,
        clock: &CLOCK,
        rent: 6_960,
    }
}

/// Whether a mint of the route withholds a transfer fee, as the corpus
/// has it: F alone.
fn withholds(steps: &[Step]) -> bool {
    steps.iter().any(|step| step.input == F || step.output == F)
}

/// **A shape and a build of the same route agree**, or both decline with
/// one word. What it compared, for the counts.
///
/// `built` knows nothing of the wallet; `closed` reads its token accounts
/// absent, and closes the middles it makes after the route: its bytes on
/// the wire are the shape's, which counts those closes, and the rest is
/// `built`'s, which declares every creation at the most.
fn agree(
    shaped: &Result<Shape, Declined>,
    built: &Result<Built, Declined>,
    closed: &Result<Built, Declined>,
    steps: &[Step],
    what: &str,
) -> bool {
    match (shaped, built, closed) {
        // The shape is the most a request makes of the route: what the
        // build that closes its middles declines, it declines; the build
        // that knows nothing, and closes nothing, may fit where neither
        // does, past a limit by a close.
        (Err(s), b, Err(c)) => {
            assert_eq!(s.label(), c.label(), "{what}: {s} / {c}");
            if let Err(b) = b {
                assert_eq!(s.label(), b.label(), "{what}: {s} / {b}");
            } else {
                assert_eq!(*s, Declined::WireLimit, "{what}");
            }
            false
        }
        (Ok(s), Ok(b), Ok(c)) => {
            let keys = dad_tx::message::keys(&WALLET, &b.instructions);
            assert_eq!(keys, dad_tx::message::keys(&WALLET, &c.instructions));
            let bytes = c.transaction.as_ref().map_or(0, Vec::len);
            assert_eq!(
                (
                    usize::from(s.keys),
                    s.compute_units,
                    s.loaded_bytes,
                    usize::from(s.wire_bytes)
                ),
                (keys, b.compute_units, b.loaded_bytes, bytes),
                "{what}: keys, compute, loaded bytes, wire bytes"
            );
            match s.spend {
                None => assert!(!b.spends_threshold, "{what}"),
                Some(route) => {
                    let head = route.head(withholds(steps));
                    assert_eq!(head == Head::Chain, b.spends_threshold, "{what}");
                    assert_eq!(
                        head != Head::Chain,
                        b.shape == BuildShape::ExactOut,
                        "{what}"
                    );
                    if head == Head::Chain {
                        assert_eq!(route.spend(withholds(steps)), b.max_amount_in, "{what}");
                    }
                }
            }
            true
        }
        (s, b, c) => panic!("{what}: the shape says {s:?}, the builds {b:?} and {c:?}"),
    }
}

/// The made-up wallets' token accounts, every one there can be on the
/// corpus' mints, read absent.
fn read_absent() -> ReadAbsent {
    let mut absent = Vec::new();
    for owner in [WALLET, RECIPIENT] {
        for mint in [S, X, Y, F, C] {
            for program in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
                absent.extend(dad_token::pda::ata(&owner, &program, &mint));
            }
        }
    }
    ReadAbsent(absent)
}

/// **Legs kept for the made-up wallets**, as an index keeps them: each
/// built once, at a tenth of the amounts asked; and ahead of a walking
/// step's, one built for three turns more, which no shape may take for
/// it.
struct Keeping {
    slots: Vec<std::cell::OnceCell<(Address, LegShape)>>,
    taken: std::cell::Cell<usize>,
    decoys: std::cell::Cell<usize>,
}

impl Keeping {
    fn new() -> Keeping {
        Keeping {
            slots: (0..256).map(|_| std::cell::OnceCell::new()).collect(),
            taken: std::cell::Cell::new(0),
            decoys: std::cell::Cell::new(0),
        }
    }

    /// Keeps the leg of `planned` asked `req` in the first free place.
    fn keep(&self, planned: &PlannedStep<'_>, req: &LegReq) -> Option<&LegShape> {
        let shape = LegShape::of(planned.pool, planned.accounts, req, &CLOCK).ok()?;
        let slot = self.slots.iter().find(|slot| slot.get().is_none())?;
        let _ = slot.set((planned.step.pool, shape));
        slot.get().map(|(_, shape)| shape)
    }
}

/// The leg kept in `slot`, where it is `pool`'s.
fn of_pool(slot: &std::cell::OnceCell<(Address, LegShape)>, pool: Address) -> Option<&LegShape> {
    slot.get()
        .filter(|(key, _)| *key == pool)
        .map(|(_, shape)| shape)
}

impl LegShapes for Keeping {
    fn kept(&self, planned: &PlannedStep<'_>, req: &LegReq) -> Option<&LegShape> {
        let pool = planned.step.pool;
        if let Some(turns) = req.walk_steps {
            let decoy = LegReq {
                walk_steps: Some(turns + 3),
                ..*req
            };
            if !self
                .slots
                .iter()
                .filter_map(|slot| of_pool(slot, pool))
                .any(|shape| shape.req == decoy)
                && self.keep(planned, &decoy).is_some()
            {
                self.decoys.set(self.decoys.get() + 1);
            }
        }
        if let Some(shape) = self
            .slots
            .iter()
            .filter_map(|slot| of_pool(slot, pool))
            .find(|shape| shape.answers(req))
        {
            self.taken.set(self.taken.get() + 1);
            return Some(shape);
        }
        let other = LegReq {
            amount_in: req.amount_in / 10 + 1,
            amount_out: req.amount_out / 10 + 1,
            ..*req
        };
        let shape = self.keep(planned, &other)?;
        self.taken.set(self.taken.get() + 1);
        Some(shape)
    }
}

/// **The shape is the build**, on every route of the corpus, both modes,
/// the fee on either side, a tip, another recipient, with and without the
/// wrap, both versions, through a deploy with every row and through one
/// without the walking pool's: every route whose build goes through
/// agrees with its shape on its keys, compute, loaded bytes and spend
/// (the build knowing nothing of the wallet, every creation at the most)
/// and on its bytes on the wire (the build reading the wallet's accounts
/// absent, every middle it makes closed after); every other is declined
/// by both with one word. A build through buffers kept across all of
/// them is the same build, and a shape whose legs its caller kept, built
/// at other amounts, is the same shape: a kept leg of other turns is not
/// taken.
#[test]
fn the_shape_of_a_route_is_its_build() {
    let c = corpus();
    let every = deploy(&[&KIT_VAULTS, &KIT_WALK, &KIT_CURVE]);
    let no_walk = deploy(&[&KIT_VAULTS, &KIT_CURVE]);
    let (mut built, mut declined) = (0, 0);
    let mut forms = std::collections::BTreeSet::new();
    let mut kept = BuildScratch::new();
    let absent = read_absent();
    let mut taken = (0, 0);
    for routes in ROUTES {
        let steps: Vec<Vec<Step>> = routes
            .iter()
            .map(|(pools, input, amount)| priced(&c, pools, *input, *amount))
            .collect();
        let planned: Vec<Vec<PlannedStep<'_>>> = routes
            .iter()
            .zip(&steps)
            .map(|((pools, ..), steps)| {
                pools
                    .iter()
                    .zip(steps)
                    .map(|(name, step)| PlannedStep {
                        pool: c.pool(name),
                        accounts: &c.chain,
                        step,
                    })
                    .collect()
            })
            .collect();
        let planned: Vec<Planned<'_>> = planned
            .iter()
            .map(|steps| Planned {
                steps,
                share_bps: 5_000,
            })
            .collect();
        let keeping = Keeping::new();
        for deploy in [&every, &no_walk] {
            for asked in every_ask() {
                let what = format!(
                    "{:?} {asked:?}",
                    routes.iter().map(|r| r.0).collect::<Vec<_>>()
                );
                let shaped = shape(&planned, &shape_request(&asked, deploy));
                // The same, its legs kept at other amounts by its caller.
                assert_eq!(
                    shape_with(
                        &planned,
                        &shape_request(&asked, deploy),
                        &keeping,
                        &mut kept
                    ),
                    shaped,
                    "{what}: legs kept"
                );
                let made = build(
                    &planned,
                    &build_request(&asked, deploy),
                    &mut BuildScratch::new(),
                );
                // A thread's buffers, kept across every build, change no
                // build.
                assert_eq!(
                    build(&planned, &build_request(&asked, deploy), &mut kept),
                    made,
                    "{what}"
                );
                if let Ok(made) = &made {
                    forms.insert((format!("{:?}", made.form), made.shape.label()));
                }
                let closed = build(
                    &planned,
                    &Request {
                        wallet: &absent,
                        ..build_request(&asked, deploy)
                    },
                    &mut BuildScratch::new(),
                );
                if agree(&shaped, &made, &closed, &steps[0], &what) {
                    built += 1;
                } else {
                    declined += 1;
                }
            }
        }
        taken.0 += keeping.taken.get();
        taken.1 += keeping.decoys.get();
    }
    // Kept legs were read, and a walking step's of other turns was there
    // to be taken and was not.
    assert!(taken.0 > 1_000 && taken.1 > 0, "{taken:?}");
    // Each form and shape of a build was met, and most cases built.
    assert_eq!(forms.len(), 5, "{forms:?}");
    assert!(
        built > 900 && declined > 300,
        "{built} built, {declined} declined"
    );
}

/// **A client's reserved keys are kept**: a route whose keys and the
/// client's own pass 64 is declined (`wire_limit`), one key fewer is
/// not; in version 0, whose bytes end first, a route whose bytes and the
/// client's keys' 32 each pass 1,232 is declined, one key fewer is not.
#[test]
fn the_keys_a_client_keeps_are_kept() {
    let c = corpus();
    let deploy = deploy(&[&KIT_VAULTS]);
    let steps = priced(&c, &["x/s", "y/x"], S, 1_000_000_000);
    let planned: Vec<PlannedStep<'_>> = ["x/s", "y/x"]
        .iter()
        .zip(&steps)
        .map(|(name, step)| PlannedStep {
            pool: c.pool(name),
            accounts: &c.chain,
            step,
        })
        .collect();
    let routes = [Planned {
        steps: &planned,
        share_bps: 10_000,
    }];
    let asked = Asked {
        mode: Mode::ExactIn,
        fee: None,
        tip: false,
        another: false,
        wrap: true,
        version: Version::V1,
    };
    let at = shape(&routes, &shape_request(&asked, &deploy)).unwrap();
    let room = 64 - at.keys;
    let keeping = |reserve_keys| ShapeRequest {
        reserve_keys,
        ..shape_request(&asked, &deploy)
    };
    assert_eq!(shape(&routes, &keeping(room)), Ok(at));
    assert_eq!(shape(&routes, &keeping(room + 1)), Err(Declined::WireLimit));
    // Version 0: its 1,232 bytes end it first, 32 a key the client keeps.
    let v0 = |reserve_keys| ShapeRequest {
        reserve_keys,
        version: Version::V0,
        ..shape_request(&asked, &deploy)
    };
    let at = shape(&routes, &v0(0)).unwrap();
    let fits = u8::try_from((1_232 - usize::from(at.wire_bytes)) / 32).unwrap();
    assert!(at.keys + fits < 64, "the keys are not what ends it");
    assert_eq!(shape(&routes, &v0(fits)), Ok(at));
    assert_eq!(shape(&routes, &v0(fits + 1)), Err(Declined::WireLimit));
}

/// **The market the search is asked on**: A to B through the walking
/// pool pays the most, and through the vaults pools less.
fn market(chain: Chain, pools: &[dad_venue::Candidate]) -> MemoryMarket {
    let registry = Registry::new([
        &KIT_CURVE as &'static dyn Venue,
        &KIT_VAULTS as &'static dyn Venue,
        &KIT_WALK as &'static dyn Venue,
    ])
    .unwrap();
    let mut market = MemoryMarket::new(&registry, Arc::new(chain));
    market.set_clock(Some(CLOCK));
    market.set_head(100);
    for at in pools {
        market.open(*at).unwrap();
    }
    market.set_hubs(&[S]);
    market
}

fn ask(input: Address, output: Address, amount: u64, mode: Mode, steps: u8) -> Ask {
    Ask {
        input,
        output,
        amount,
        mode,
        slippage_bps: 50,
        max_steps: steps,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: Limits::NONE,
        work: 4_096,
        until: None,
        sample_deep: false,
    }
}

/// **A served answer, built**: its routes on the market's pools, for the
/// made-up wallets and the shape's request.
fn build_served<M: Market>(m: &M, answer: &Answer, req: &Request<'_>) -> Result<Built, Declined> {
    let pins: Vec<_> = answer
        .routes
        .iter()
        .flat_map(|route| route.steps.iter())
        .map(|step| m.pool(step.pool_id).unwrap())
        .collect();
    let helds: Vec<_> = pins.iter().map(Pinned::held).collect();
    let mut held = helds.iter();
    let planned: Vec<Vec<PlannedStep<'_>>> = answer
        .routes
        .iter()
        .map(|route| {
            route
                .steps
                .iter()
                .zip(held.by_ref())
                .map(|(step, held)| PlannedStep {
                    pool: held.pool,
                    accounts: held.accounts,
                    step,
                })
                .collect()
        })
        .collect();
    let routes: Vec<Planned<'_>> = planned
        .iter()
        .zip(answer.routes.iter())
        .map(|(steps, route)| Planned {
            steps,
            share_bps: route.share_bps,
        })
        .collect();
    build(&routes, req, &mut BuildScratch::new())
}

/// Every route a search is asked whether it builds is one.
struct Always;

impl Buildable for Always {
    fn shape(&self, _routes: &[Route], _ask: &Ask) -> Result<Shape, &'static str> {
        Ok(Shape {
            keys: 20,
            compute_units: 100_000,
            loaded_bytes: 10_000,
            wire_bytes: 600,
            spend: None,
        })
    }
}

/// **Every route a search serves builds**. A to B pays most
/// through the walking pool, a venue the deploy's config has no row for:
/// alone it is sent as its own instruction, but in a route of two steps
/// it does not build (`venue_not_allowed`). Asked through the shape, the
/// search serves the route through the vaults pools, which builds, and
/// whose shape is its build; asked of a build that takes every route, it
/// serves the walking route, which the build declines.
#[test]
fn every_route_a_search_serves_builds() {
    let mut chain = Chain::new();
    let (a, b) = (address("shape coin a"), address("shape coin b"));
    let e12 = 1_000_000_000_000u64;
    let mut at = Vec::new();
    for (key, base, quote, held, fee) in [
        ("a/s", a, S, [e12, e12], 30),
        ("b/s", b, S, [e12, e12], 30),
        ("a/x", a, X, [e12, e12], 400),
        ("b/x", b, X, [e12, e12], 400),
    ] {
        let spec = VaultsSpec::new(address(key), base, quote, held).fee(fee);
        spec.put(&mut chain);
        at.push(spec.candidate());
    }
    // A to S on the walking pool, at a better price than A's pool to S.
    let walk = WalkSpec::new(address("a/s walk"), a, S).fee(1);
    walk.put(&mut chain);
    at.push(walk.candidate());
    let m = market(chain, &at);
    let curve_only = deploy(&[&KIT_CURVE]);
    let deploy = deploy(&[&KIT_VAULTS, &KIT_CURVE]);
    let asked = Asked {
        mode: Mode::ExactIn,
        fee: None,
        tip: false,
        another: false,
        wrap: true,
        version: Version::V1,
    };
    let scratch = RefCell::new(BuildScratch::new());
    let shaping = Buildability {
        market: &m,
        request: shape_request(&asked, &deploy),
        kept: &NoneKept,
        scratch: &scratch,
    };
    let the_ask = ask(a, b, 1_000_000, Mode::ExactIn, 2);
    let served = quote(&m, &shaping, &the_ask, None, &mut Scratch::new()).unwrap();
    let req = build_request(&asked, &deploy);
    let built = build_served(&m, &served, &req).unwrap();
    let route = &served.routes[0];
    assert_eq!(route.steps.len(), 2);
    let via: Vec<Address> = route.steps.iter().map(|s| s.pool).collect();
    assert_eq!(via, [address("a/s"), address("b/s")]);
    let shaped = shaping.shape(&served.routes, &the_ask).unwrap();
    assert_eq!(
        (shaped.compute_units, shaped.loaded_bytes),
        (built.compute_units, built.loaded_bytes)
    );
    // The same ask, of a build that takes every route.
    let unchecked = quote(&m, &Always, &the_ask, None, &mut Scratch::new()).unwrap();
    assert_eq!(unchecked.routes[0].steps[0].pool, address("a/s walk"));
    assert_eq!(
        build_served(&m, &unchecked, &req).unwrap_err().label(),
        "venue_not_allowed"
    );
    // A one-step ask on the walking pool alone is served, and built as
    // its own instruction.
    let one = ask(a, S, 1_000_000, Mode::ExactIn, 1);
    let served = quote(&m, &shaping, &one, None, &mut Scratch::new()).unwrap();
    assert_eq!(served.routes[0].steps[0].pool, address("a/s walk"));
    assert_eq!(build_served(&m, &served, &req).unwrap().form, Form::Direct);
    // Nothing that builds: the build's word.
    let nothing = Buildability {
        market: &m,
        request: shape_request(&asked, &curve_only),
        kept: &NoneKept,
        scratch: &scratch,
    };
    assert_eq!(
        quote(&m, &nothing, &the_ask, None, &mut Scratch::new()).unwrap_err(),
        NoAnswer::Unbuildable("venue_not_allowed")
    );
}

/// **An exact-out route spends by the build's rule, ranked and built**:
/// the search's word that a route spends its cap is the build's, on a
/// route whose first pool pins its output, on one through a coin whose
/// transfers withhold, which keeps the chain, and on one whose first
/// pool pins nothing.
#[test]
fn an_exact_out_route_spends_as_it_is_built() {
    let mut chain = Chain::new();
    chain.put(F, Mint::spl(6).with_fee(70, 1_000_000_000).account());
    let (a, b) = (address("shape coin a"), address("shape coin b"));
    let e12 = 1_000_000_000_000u64;
    let mut at = Vec::new();
    for (key, base, quote, program) in [
        ("a/s", a, S, TOKEN_PROGRAM),
        ("b/s", b, S, TOKEN_PROGRAM),
        ("f/s", F, S, TOKEN_2022_PROGRAM),
    ] {
        let spec =
            VaultsSpec::new(address(key), base, quote, [e12, e12]).programs(program, TOKEN_PROGRAM);
        spec.put(&mut chain);
        at.push(spec.candidate());
    }
    let walk = WalkSpec::new(address("x/s walk"), X, S);
    walk.put(&mut chain);
    at.push(walk.candidate());
    let m = market(chain, &at);
    let deploy = deploy(&[&KIT_VAULTS, &KIT_WALK]);
    let asked = Asked {
        mode: Mode::ExactOut,
        fee: None,
        tip: false,
        another: false,
        wrap: true,
        version: Version::V1,
    };
    let scratch = RefCell::new(BuildScratch::new());
    let shaping = Buildability {
        market: &m,
        request: shape_request(&asked, &deploy),
        kept: &NoneKept,
        scratch: &scratch,
    };
    let req = build_request(&asked, &deploy);
    // Pinned, withholding at the end, withholding at the start, a first
    // pool that pins nothing, a pinned head before a pool that walks.
    let cases = [
        (a, b, true),
        (a, F, false),
        (F, a, false),
        (X, b, false),
        (a, X, true),
    ];
    for (input, output, pinned) in cases {
        let amount = 1_000_000;
        let the_ask = ask(input, output, amount, Mode::ExactOut, 2);
        let served = quote(&m, &shaping, &the_ask, None, &mut Scratch::new())
            .unwrap_or_else(|why| panic!("{input} {output}: {why:?}"));
        let built = build_served(&m, &served, &req).unwrap();
        assert_eq!(
            served.spends_threshold, built.spends_threshold,
            "{input} to {output}"
        );
        let shaped = shaping.shape(&served.routes, &the_ask).unwrap();
        let steps = &served.routes[0].steps;
        let route = shaped.spend.unwrap();
        assert_eq!(
            route.spends_cap(withholds(steps)),
            built.spends_threshold,
            "{input} to {output}"
        );
        assert_eq!(steps.len(), 2, "{input} to {output}");
        assert_eq!(
            built.shape == BuildShape::ExactOut,
            pinned,
            "{input} to {output}"
        );
        assert_eq!(built.spends_threshold, !pinned, "{input} to {output}");
    }
}

/// **A walking leg of an exact-out route is declared from the turns of
/// the most it is fed**: the chain through the walking pool, which pins
/// nothing, is fed its cap, half again its quote at 5,000 basis points,
/// and walks more bins than its quote did. The build asks the pool again
/// and declares the leg from those turns: the limit is the one the route
/// gets where its step says them itself, and more than where it is fed
/// its quote alone (at no slippage).
#[test]
fn a_walking_leg_is_declared_from_the_turns_of_the_most_it_is_fed() {
    let c = corpus();
    let deploy = deploy(&[&KIT_VAULTS, &KIT_WALK]);
    let walk = c.pool("x/s walk");
    let turns = |amount: u64| {
        walk.quote(&Query {
            accounts: &c.chain,
            clock: &CLOCK,
            input: S,
            amount,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
        .unwrap()
        .walk_steps
        .unwrap()
    };
    // An amount whose cap at 5,000 basis points walks more bins.
    let amount = (1..200u64)
        .map(|n| n * 100_000_000_000)
        .find(|amount| turns(dad_venue::max_in(*amount, 5_000)) > turns(*amount))
        .expect("an amount whose cap walks more");
    let (quoted, at_cap) = (turns(amount), turns(dad_venue::max_in(amount, 5_000)));
    let steps = priced(&c, &["x/s walk", "y/x"], S, amount);
    assert_eq!(steps[0].walk_steps, Some(quoted));
    let run = |steps: &[Step], slippage_bps: u32| {
        let planned: Vec<PlannedStep<'_>> = ["x/s walk", "y/x"]
            .iter()
            .zip(steps)
            .map(|(name, step)| PlannedStep {
                pool: c.pool(name),
                accounts: &c.chain,
                step,
            })
            .collect();
        let asked = Asked {
            mode: Mode::ExactOut,
            fee: None,
            tip: false,
            another: false,
            wrap: true,
            version: Version::V1,
        };
        let req = Request {
            slippage_bps,
            ..build_request(&asked, &deploy)
        };
        build(
            &[Planned {
                steps: &planned,
                share_bps: 10_000,
            }],
            &req,
            &mut BuildScratch::new(),
        )
        .unwrap()
    };
    let fed_its_cap = run(&steps, 5_000);
    assert!(fed_its_cap.spends_threshold);
    let said = [
        Step {
            walk_steps: Some(at_cap),
            ..steps[0]
        },
        steps[1],
    ];
    assert_eq!(fed_its_cap.compute_units, run(&said, 5_000).compute_units);
    // At no slippage the cap is the quote, and the turns the quote's.
    let fed_its_quote = run(&steps, 0);
    assert_eq!(
        fed_its_cap.compute_units - fed_its_quote.compute_units,
        (u32::from(at_cap - quoted) * 3_000) * 6 / 5,
        "three thousand units a bin, and a fifth"
    );
}

/// What a wallet that reads its own token accounts absent knows: each of
/// `absent` is not on chain, and nothing else is known.
struct ReadAbsent(Vec<Address>);

impl dad_assembler::WalletFacts for ReadAbsent {
    fn fact(&self, account: &Address) -> dad_assembler::Fact {
        if self.0.contains(account) {
            dad_assembler::Fact::Absent
        } else {
            dad_assembler::Fact::NotKnown
        }
    }
}

/// **A wallet never builds past its shape**: the made-up wallet with each
/// of its token accounts read absent, as a request that reads them once
/// knows them, gets the middles of its routes closed after them, which a
/// wallet that knows nothing does not. On every route of the corpus with
/// a middle, both modes, the fee either side, a tip, another recipient,
/// with and without the wrap, both versions: where the shape builds, the
/// build does, and its keys, bytes on the wire, loaded bytes and compute
/// are at most the shape's.
#[test]
fn a_wallet_whose_middles_are_read_absent_never_builds_past_its_shape() {
    let c = corpus();
    let deploy = deploy(&[&KIT_VAULTS, &KIT_WALK, &KIT_CURVE]);
    let facts = read_absent();
    let (mut compared, mut closes) = (0, 0);
    for routes in [&ROUTES[1], &ROUTES[2], &ROUTES[3], &ROUTES[5], &ROUTES[7]] {
        let steps: Vec<Vec<Step>> = routes
            .iter()
            .map(|(pools, input, amount)| priced(&c, pools, *input, *amount))
            .collect();
        let planned: Vec<Vec<PlannedStep<'_>>> = routes
            .iter()
            .zip(&steps)
            .map(|((pools, ..), steps)| {
                pools
                    .iter()
                    .zip(steps)
                    .map(|(name, step)| PlannedStep {
                        pool: c.pool(name),
                        accounts: &c.chain,
                        step,
                    })
                    .collect()
            })
            .collect();
        let planned: Vec<Planned<'_>> = planned
            .iter()
            .map(|steps| Planned {
                steps,
                share_bps: 10_000,
            })
            .collect();
        for asked in every_ask() {
            let what = format!(
                "{:?} {asked:?}",
                routes.iter().map(|r| r.0).collect::<Vec<_>>()
            );
            let Ok(shaped) = shape(&planned, &shape_request(&asked, &deploy)) else {
                continue;
            };
            let req = Request {
                wallet: &facts,
                ..build_request(&asked, &deploy)
            };
            let built = build(&planned, &req, &mut BuildScratch::new())
                .unwrap_or_else(|why| panic!("{what}: shaped, and the build says {why}"));
            closes += built
                .instructions
                .iter()
                .filter(|ix| ix.data == [9] && ix.program_id == TOKEN_PROGRAM)
                .count();
            let keys = dad_tx::message::keys(&WALLET, &built.instructions);
            let bytes = built.transaction.as_ref().map_or(0, Vec::len);
            assert!(usize::from(shaped.keys) >= keys, "{what}: keys");
            assert!(
                usize::from(shaped.wire_bytes) >= bytes,
                "{what}: {bytes} bytes"
            );
            assert!(shaped.loaded_bytes >= built.loaded_bytes, "{what}: loaded");
            assert!(
                shaped.compute_units >= built.compute_units,
                "{what}: compute"
            );
            compared += 1;
        }
    }
    assert!(
        compared > 100 && closes > compared,
        "{compared} compared, {closes} closes"
    );
}

/// The compute limit of the exact-out route of `pools` and `steps`, at
/// `slippage_bps`, for the made-up wallet; or its decline.
fn exact_out_limit(
    c: &Corpus,
    deploy: &Deploy,
    pools: &[&dyn Pool],
    steps: &[Step],
    slippage_bps: u32,
) -> Result<Built, Declined> {
    let planned: Vec<PlannedStep<'_>> = pools
        .iter()
        .zip(steps)
        .map(|(pool, step)| PlannedStep {
            pool: *pool,
            accounts: &c.chain,
            step,
        })
        .collect();
    let asked = Asked {
        mode: Mode::ExactOut,
        fee: None,
        tip: false,
        another: false,
        wrap: true,
        version: Version::V1,
    };
    let req = Request {
        slippage_bps,
        ..build_request(&asked, deploy)
    };
    build(
        &[Planned {
            steps: &planned,
            share_bps: 10_000,
        }],
        &req,
        &mut BuildScratch::new(),
    )
}

/// What `pool` pays for `amount` of `input`, exact in, and the turns it
/// walks for it.
fn pays(c: &Corpus, pool: &dyn Pool, input: Address, amount: u64) -> Option<(u64, Option<u16>)> {
    pool.quote(&Query {
        accounts: &c.chain,
        clock: &CLOCK,
        input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })
    .ok()
    .map(|quoted| (quoted.amount, quoted.walk_steps))
}

/// **A walking leg after the first is declared from the turns it walks
/// fed what the leg before pays at the cap**: F, whose transfers
/// withhold, to wrapped SOL on a deep pool, then wrapped SOL to X on the
/// walking pool, exact out at 5,000 basis points, is the chain fed its
/// cap. The first pool pays half again what it was quoted for, and the
/// walking pool walks more bins for that: the limit is the one the route
/// gets where its second step says those turns itself.
#[test]
fn a_walking_leg_after_the_first_is_declared_from_what_the_chain_feeds_it() {
    let mut c = corpus();
    let deep = VaultsSpec::new(
        address("f/s deep"),
        F,
        S,
        [1_000_000_000_000_000, 1_000_000_000_000_000],
    )
    .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
    deep.put(&mut c.chain);
    let deep = KIT_VAULTS.open(&deep.candidate(), &c.chain).unwrap();
    let walk = c.pool("x/s walk");
    let deploy = deploy(&[&KIT_VAULTS, &KIT_WALK]);
    let found = (1..200u64).map(|n| n * 100_000_000_000).find_map(|amount| {
        let (quoted, _) = pays(&c, &*deep, F, amount)?;
        let (_, at_quote) = pays(&c, walk, S, quoted)?;
        let (fed, _) = pays(&c, &*deep, F, dad_venue::max_in(amount, 5_000))?;
        let (_, at_cap) = pays(&c, walk, S, fed)?;
        (at_cap > at_quote).then_some((amount, at_quote?, at_cap?))
    });
    let (amount, at_quote, at_cap) = found.expect("an amount whose cap walks more");
    let first = {
        let (out, _) = pays(&c, &*deep, F, amount).unwrap();
        Step {
            pool: deep.key(),
            input: F,
            output: S,
            amount_in: amount,
            amount_out: out,
            walk: Walk::WIDEST,
            ..Step::default()
        }
    };
    let second = priced(&c, &["x/s walk"], S, first.amount_out)[0];
    assert_eq!(second.walk_steps, Some(at_quote));
    let pools: [&dyn Pool; 2] = [&*deep, walk];
    let fed_its_cap = exact_out_limit(&c, &deploy, &pools, &[first, second], 5_000).unwrap();
    assert!(fed_its_cap.spends_threshold);
    let said = Step {
        walk_steps: Some(at_cap),
        ..second
    };
    assert_eq!(
        fed_its_cap.compute_units,
        exact_out_limit(&c, &deploy, &pools, &[first, said], 5_000)
            .unwrap()
            .compute_units
    );
}

/// **A walking leg its pool does not price at what the chain feeds it is
/// declined**, not declared from its quote's turns: the walking pool
/// fills a buy of wrapped SOL into X near what its arrays hold, and not
/// twice that, the cap at 10,000 basis points (`unbuildable`). At no
/// slippage the cap is the quote, which it fills.
#[test]
fn a_walking_leg_that_does_not_price_at_the_cap_is_declined() {
    let c = corpus();
    let walk = c.pool("x/s walk");
    let deploy = deploy(&[&KIT_VAULTS, &KIT_WALK]);
    let amount = (1..400u64)
        .map(|n| n * 100_000_000_000)
        .find(|amount| {
            pays(&c, walk, S, *amount).is_some()
                && pays(&c, walk, S, dad_venue::max_in(*amount, 10_000)).is_none()
        })
        .expect("an amount the walk fills and its cap does not");
    let steps = priced(&c, &["x/s walk", "y/x"], S, amount);
    let pools: [&dyn Pool; 2] = [walk, c.pool("y/x")];
    assert_eq!(
        exact_out_limit(&c, &deploy, &pools, &steps, 10_000).unwrap_err(),
        Declined::Unbuildable(
            "a walking leg of an exact-out chain does not price at what the chain feeds it"
        )
    );
    assert!(exact_out_limit(&c, &deploy, &pools, &steps, 0).is_ok());
}

/// **A venue that judges every wallet costs what its legs cost**: on every
/// route of the corpus and every ask, at the keys a message has and past
/// them, its shape is the one of the same venue judging none, or declined
/// with the same word, its legs kept or not. A build is another matter: with
/// the wallet's account not held it is declined `not_held` for whoever asks,
/// a shape's made-up wallet too, and with it read not on chain it is the
/// other venue's build.
#[test]
fn a_venue_that_judges_every_wallet_is_measured_and_not_built() {
    let (plain, judges) = (corpus(), corpus_on(&KIT_JUDGES));
    let mut read = corpus_on(&KIT_JUDGES);
    read.chain.gone(standing(&WALLET));
    let deploy = deploy(&[&KIT_VAULTS, &KIT_WALK, &KIT_CURVE]);
    let (mut shaped, mut declined, mut unjudged) = (0, 0, 0);
    for routes in ROUTES {
        let steps: Vec<Vec<Step>> = routes
            .iter()
            .map(|(pools, input, amount)| priced(&plain, pools, *input, *amount))
            .collect();
        let crosses = |c: &Corpus, name: &str| c.pool(name).info().id == KIT_JUDGES.info().id;
        let vaults = routes
            .iter()
            .any(|(pools, ..)| pools.iter().any(|name| crosses(&plain, name)));
        let on = |c: &Corpus, asked: &Asked, reserve_keys: u8| {
            let planned: Vec<Vec<PlannedStep<'_>>> = routes
                .iter()
                .zip(&steps)
                .map(|((pools, ..), steps)| {
                    let steps = pools.iter().zip(steps);
                    steps
                        .map(|(name, step)| PlannedStep {
                            pool: c.pool(name),
                            accounts: &c.chain,
                            step,
                        })
                        .collect()
                })
                .collect();
            let planned: Vec<Planned<'_>> = planned
                .iter()
                .map(|steps| Planned {
                    steps,
                    share_bps: if routes.len() == 1 { 10_000 } else { 5_000 },
                })
                .collect();
            let req = ShapeRequest {
                reserve_keys,
                ..shape_request(asked, &deploy)
            };
            let shape = shape(&planned, &req);
            let mut scratch = BuildScratch::new();
            assert_eq!(
                shape_with(&planned, &req, &Keeping::new(), &mut scratch),
                shape
            );
            (
                shape,
                build(&planned, &build_request(asked, &deploy), &mut scratch),
            )
        };
        for asked in every_ask() {
            for reserve_keys in [0, 60] {
                let (want, built) = on(&plain, &asked, reserve_keys);
                let (got, blind) = on(&judges, &asked, reserve_keys);
                assert_eq!(got, want, "{asked:?}");
                match got {
                    Ok(_) => shaped += 1,
                    Err(_) => declined += 1,
                }
                assert_eq!(on(&read, &asked, reserve_keys).1, built, "{asked:?}");
                if vaults && built.is_ok() {
                    let Err(Declined::Leg { why, .. }) = blind else {
                        panic!("{asked:?}: built for a wallet not judged");
                    };
                    assert_eq!(why, Decline::NotHeld(standing(&WALLET)));
                    unjudged += 1;
                }
            }
        }
    }
    assert!(
        shaped > 100 && declined > 100 && unjudged > 100,
        "{shaped} shaped, {declined} declined, {unjudged} unjudged"
    );
}
