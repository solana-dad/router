//! **The rent a build leaves the payer short of**, on the kit's made-up
//! venues: what each token account the transaction creates deposits at
//! its mint's length, what the legs' own instructions take, what the
//! transaction's own closes give back, and when the number is exact.

use std::sync::Arc;

use dad_assembler::{
    build, BuildScratch, Built, Declined, Deploy, Fact, Planned, PlannedStep, Priority, Request,
    WalletFacts,
};
use dad_search::route::Step;
use dad_testkit::accounts::{address, Chain, Mint};
use dad_testkit::curve::{CurveSpec, CurveState};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_CURVE, KIT_VAULTS};
use dad_token::account::TOKEN_ACCOUNT_LEN;
use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::{mint, pda, rent::exempt};
use dad_tx::wire::Version;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Venue, Walk,
};
use dad_wire::admin::Params;
use dad_wire::config::{ConfigMut, CANONICAL_T22_DENIED, CONFIG_LEN};
use dad_wire::consts::PROGRAM_ID;
use dad_wire::wire::SwapView;

const TRADER: Address = address("rent trader");
const S: Address = WRAPPED_SOL_MINT;
const X: Address = address("rent coin x");
const Y: Address = address("rent coin y");
/// A coin of Token-2022 with a transfer fee, whose accounts are longer.
const T: Address = address("rent coin t, token 2022");
/// A coin sold on a launch curve for native SOL.
const C: Address = address("rent coin c, on a curve");
const RATE: u64 = 5_080;

struct Facts(Vec<(Address, Fact)>);

impl WalletFacts for Facts {
    fn fact(&self, account: &Address) -> Fact {
        self.0
            .iter()
            .find(|(key, _)| key == account)
            .map_or(Fact::NotKnown, |(_, fact)| *fact)
    }
}

fn deploy() -> Deploy {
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
    for (slot, venue) in [&KIT_VAULTS as &dyn Venue, &KIT_CURVE].iter().enumerate() {
        let row = venue.row().of(venue.info()).unwrap();
        assert!(written.set_row(slot, &row.encode()));
    }
    written.set_n_slots(2);
    Deploy {
        program: Address::new_from_array(PROGRAM_ID),
        config: Address::new_from_array(config),
        config_data: data,
        program_bytes: 80_040,
    }
}

struct Market {
    chain: Chain,
    x_s: Arc<dyn Pool>,
    y_x: Arc<dyn Pool>,
    t_s: Arc<dyn Pool>,
    x_s_two: Arc<dyn Pool>,
    /// A curve of `C` against native SOL, that holds SOL to buy back.
    curve: Arc<dyn Pool>,
}

fn market() -> Market {
    let mut chain = Chain::new();
    chain.put(T, Mint::spl(6).with_fee(50, 1_000_000).account());
    let e12 = 1_000_000_000_000u64;
    let mut open = |key: &str, base, quote, program| {
        let spec = VaultsSpec::new(address(key), base, quote, [4 * e12, e12])
            .programs(program, TOKEN_PROGRAM);
        spec.put(&mut chain);
        KIT_VAULTS.open(&spec.candidate(), &chain).unwrap()
    };
    let x_s = open("rent x/s", X, S, TOKEN_PROGRAM);
    let y_x = open("rent y/x", Y, X, TOKEN_PROGRAM);
    let t_s = open("rent t/s", T, S, TOKEN_2022_PROGRAM);
    let x_s_two = open("rent x/s two", X, S, TOKEN_PROGRAM);
    let curve = CurveSpec {
        state: CurveState {
            real_quote: 10_000_000_000,
            ..CurveState::LAUNCH
        },
        ..CurveSpec::new(C)
    };
    curve.put(&mut chain);
    let curve = KIT_CURVE.open(&curve.candidate(), &chain).unwrap();
    Market {
        chain,
        x_s,
        y_x,
        t_s,
        x_s_two,
        curve,
    }
}

fn priced(accounts: &dyn Accounts, pools: &[&dyn Pool], input: Address, amount: u64) -> Vec<Step> {
    let (mut input, mut amount) = (input, amount);
    let mut steps = Vec::new();
    for pool in pools {
        let quoted = pool
            .quote(&Query {
                accounts,
                clock: &CLOCK,
                input,
                amount,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
            .unwrap();
        let output = pool.pair().other(&input).unwrap().mint;
        steps.push(Step {
            pool: pool.key(),
            input,
            output,
            amount_in: amount,
            amount_out: quoted.amount,
            walk: Walk::WIDEST,
            ..Step::default()
        });
        (input, amount) = (output, quoted.amount);
    }
    steps
}

fn request<'a>(deploy: &'a Deploy, wallet: &'a dyn WalletFacts) -> Request<'a> {
    Request {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        min_profit: None,
        fee: None,
        tip: None,
        priority: Priority::None,
        wrap_sol: true,
        version: Version::V1,
        deploy,
        images: &[],
        blockhash: None,
        wallet,
        clock: &CLOCK,
        rent: RATE,
    }
}

fn run(
    routes: &[(&[&dyn Pool], &[Step])],
    accounts: &dyn Accounts,
    req: &Request<'_>,
) -> Result<Built, Declined> {
    let planned: Vec<Vec<PlannedStep<'_>>> = routes
        .iter()
        .map(|(pools, steps)| {
            pools
                .iter()
                .zip(steps.iter())
                .map(|(pool, step)| PlannedStep {
                    pool: *pool,
                    accounts,
                    step,
                })
                .collect()
        })
        .collect();
    let routes: Vec<Planned<'_>> = planned
        .iter()
        .map(|steps| Planned {
            steps,
            share_bps: 5_000,
        })
        .collect();
    build(&routes, req, &mut BuildScratch::new())
}

fn ata(mint: &Address, program: &Address) -> Address {
    pda::ata(&TRADER, program, mint).unwrap()
}

/// The rent of a token account of the token program.
fn spl() -> u64 {
    exempt(TOKEN_ACCOUNT_LEN, RATE)
}

/// **Each account the transaction creates deposits its rent, and what it
/// closes again comes back.** Wrapped SOL to X to Y, nothing known: the
/// three accounts are created, the wrapped one is closed after; the
/// payer is short of two accounts' rent. The number is the most it can
/// be, and said not exact: an account not known may be there.
#[test]
fn what_is_created_deposits_and_what_is_closed_comes_back() {
    let m = market();
    let deploy = deploy();
    let steps = priced(&m.chain, &[&*m.x_s, &*m.y_x], S, 1_000_000_000);
    let built = run(
        &[(&[&*m.x_s, &*m.y_x], &steps)],
        &m.chain,
        &request(&deploy, &Facts(Vec::new())),
    )
    .unwrap();
    assert_eq!(built.rent.deposited, 3 * spl());
    assert_eq!(built.rent.refunded, spl());
    assert_eq!(built.rent.retained(), 2 * spl());
    assert!(!built.rent.exact);
}

/// **The rent is exact where every creation's state was read here**:
/// with the three accounts read absent, it is exact, and the middle
/// account the transaction made and emptied is closed and comes back;
/// with one of them known to be there, it is not created and deposits
/// nothing; with one not known, the rent is the same and not exact.
#[test]
fn the_rent_is_exact_where_every_creation_was_read() {
    let m = market();
    let deploy = deploy();
    let steps = priced(&m.chain, &[&*m.x_s, &*m.y_x], S, 1_000_000_000);
    let (wrapped, x, y) = (
        ata(&S, &TOKEN_PROGRAM),
        ata(&X, &TOKEN_PROGRAM),
        ata(&Y, &TOKEN_PROGRAM),
    );
    let route: (&[&dyn Pool], &[Step]) = (&[&*m.x_s, &*m.y_x], &steps);
    let absent = Facts(vec![
        (wrapped, Fact::Absent),
        (x, Fact::Absent),
        (y, Fact::Absent),
    ]);
    let built = run(&[route], &m.chain, &request(&deploy, &absent)).unwrap();
    assert!(built.rent.exact);
    assert_eq!(
        (built.rent.deposited, built.rent.refunded),
        (3 * spl(), 2 * spl())
    );
    let there = Facts(vec![
        (wrapped, Fact::Absent),
        (x, Fact::Absent),
        (y, Fact::Exists),
    ]);
    let built = run(&[route], &m.chain, &request(&deploy, &there)).unwrap();
    assert!(built.rent.exact);
    assert_eq!(
        (built.rent.deposited, built.rent.refunded),
        (2 * spl(), 2 * spl())
    );
    let lamports = Facts(vec![
        (wrapped, Fact::Absent),
        (x, Fact::Absent),
        (y, Fact::Lamports(1_000)),
    ]);
    assert!(
        run(&[route], &m.chain, &request(&deploy, &lamports))
            .unwrap()
            .rent
            .exact
    );
    let one_not_known = Facts(vec![(wrapped, Fact::Absent), (x, Fact::Absent)]);
    let built = run(&[route], &m.chain, &request(&deploy, &one_not_known)).unwrap();
    assert!(!built.rent.exact);
    assert_eq!(built.rent.deposited, 3 * spl());
}

/// **A Token-2022 account is as long as its mint makes it**: wrapped SOL
/// to T, whose mint carries a transfer fee, deposits the rent of the
/// account the mint asks for, exact where every creation was read; with
/// the mint's bytes not held, the least a Token-2022 account is, and not
/// exact.
#[test]
fn a_token_2022_account_is_as_long_as_its_mint_makes_it() {
    let m = market();
    let deploy = deploy();
    let steps = priced(&m.chain, &[&*m.t_s], S, 1_000_000_000);
    let (wrapped, t) = (ata(&S, &TOKEN_PROGRAM), ata(&T, &TOKEN_2022_PROGRAM));
    let absent = Facts(vec![(wrapped, Fact::Absent), (t, Fact::Absent)]);
    let route: (&[&dyn Pool], &[Step]) = (&[&*m.t_s], &steps);
    let built = run(&[route], &m.chain, &request(&deploy, &absent)).unwrap();
    let held = match m.chain.get(&T) {
        dad_venue::Held::Present(account) => account,
        _ => unreachable!(),
    };
    let len = mint::token_account_len(&held.data, &TOKEN_2022_PROGRAM)
        .unwrap()
        .unwrap();
    assert!(len > dad_tx::cost::TOKEN_2022_ACCOUNT_LEN_LEAST);
    assert!(built.rent.exact);
    assert_eq!(built.rent.deposited, spl() + exempt(len, RATE));
    assert_eq!(built.rent.refunded, spl());
    // The mint not held: the least, not exact.
    let hiding = Hiding(&m.chain, T);
    let built = run(&[route], &hiding, &request(&deploy, &absent)).unwrap();
    assert!(!built.rent.exact);
    assert_eq!(
        built.rent.deposited,
        spl() + exempt(dad_tx::cost::TOKEN_2022_ACCOUNT_LEN_LEAST, RATE)
    );
}

/// A chain that holds what `chain` holds but one account.
struct Hiding<'a>(&'a Chain, Address);

impl Accounts for Hiding<'_> {
    fn get(&self, key: &Address) -> dad_venue::Held {
        if *key == self.1 {
            dad_venue::Held::NotHeld
        } else {
            self.0.get(key)
        }
    }
}

/// A pool whose legs take `rent` lamports of the payer's for an account
/// its venue makes, of which the last number is paid ahead of the swap,
/// by an instruction of the leg's `before`.
struct Renting(Arc<dyn Pool>, u64, u64);

impl Pool for Renting {
    fn info(&self) -> &'static Info {
        self.0.info()
    }
    fn key(&self) -> Address {
        self.0.key()
    }
    fn pair(&self) -> Pair {
        self.0.pair()
    }
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.0.reads(input, walk, accounts)
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.0.quote(q)
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.0.at_spot(q)
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let mut leg = self.0.leg(req, accounts, clock)?;
        leg.payer_rent = self.1;
        leg.rent_ahead = self.2;
        if self.2 > 0 {
            leg.before.push(dad_tx::ix::transfer(
                &req.payer,
                &address("rent ahead"),
                self.2,
            ));
        }
        Ok(leg)
    }
}

/// **What a leg's own instructions take is the payer's too**: a leg that
/// takes 1,000,000 lamports of rent beside the swap deposits them, and
/// they are what the program lets the payer's lamports fall by in the
/// call; a split's two routes deposit both legs' rent, and create the
/// accounts they share once.
#[test]
fn a_legs_own_rent_and_a_splits_are_counted() {
    let m = market();
    let deploy = deploy();
    let renting = Renting(Arc::clone(&m.x_s), 1_000_000, 0);
    let steps = priced(&m.chain, &[&renting], S, 1_000_000_000);
    let (wrapped, x) = (ata(&S, &TOKEN_PROGRAM), ata(&X, &TOKEN_PROGRAM));
    let absent = Facts(vec![(wrapped, Fact::Absent), (x, Fact::Absent)]);
    let built = run(
        &[(&[&renting], &steps)],
        &m.chain,
        &request(&deploy, &absent),
    )
    .unwrap();
    assert_eq!(built.rent.deposited, 2 * spl() + 1_000_000);
    assert_eq!(built.rent.refunded, spl());
    let renting_two = Renting(Arc::clone(&m.x_s_two), 300_000, 0);
    let a = priced(&m.chain, &[&renting], S, 600_000_000);
    let b = priced(&m.chain, &[&renting_two], S, 400_000_000);
    let built = run(
        &[(&[&renting], &a), (&[&renting_two], &b)],
        &m.chain,
        &request(&deploy, &absent),
    )
    .unwrap();
    assert_eq!(built.rent.deposited, 2 * spl() + 1_300_000);
    assert_eq!(built.rent.refunded, spl());
    assert!(built.rent.exact);
}

/// The claims of the `swap` instruction of `built`, as `(account, lo, hi)`.
fn claims(built: &Built) -> Vec<(Address, i64, i64)> {
    let swap = &built.instructions[usize::from(built.swaps[0])];
    let view = SwapView::parse(&swap.data, swap.accounts.len()).unwrap();
    view.claims()
        .map(|claim| {
            (
                swap.accounts[usize::from(claim.acct_ix)].pubkey,
                claim.lo,
                claim.hi,
            )
        })
        .collect()
}

/// The rate `(num, den)` the `swap` instruction holds its first step to.
fn rate(built: &Built) -> (u32, u32) {
    let swap = &built.instructions[usize::from(built.swaps[0])];
    let view = SwapView::parse(&swap.data, swap.accounts.len()).unwrap();
    let step = view.steps().next().unwrap();
    (step.rate_num_raw, step.rate_den_raw)
}

/// **Rent a leg pays ahead of its swap is no room in the swap.** The
/// program measures the payer across the `swap` instruction alone; what
/// a leg's `before` pays, at the top level, never reaches it. A leg that
/// takes 1,000,000 lamports of rent, of which it pays some ahead: the
/// build deposits the whole, and lets the payer's lamports fall in the
/// swap by the rest alone, wherever the swap's checks carry it:
///
/// - wrapped SOL to `X`, no end native: the payer's box;
/// - native SOL to the curve's coin: the source's box, the deposit and
///   that rest;
/// - the curve's coin to native SOL: the destination's floor, the least
///   return less that rest, and the step's rate, net of it;
/// - native SOL to the curve's coin and back: the one box of the payer's
///   lamports, both start and end, the least return less the seed and
///   less the rest of both legs.
#[test]
fn rent_a_leg_pays_ahead_is_no_room_in_the_swap() {
    let m = market();
    let deploy = deploy();
    let facts = Facts(Vec::new());
    let req = request(&deploy, &facts);
    let rent = 1_000_000u64;
    for ahead in [0, 1, 400_000, rent - 1, rent] {
        let in_swap = i64::try_from(rent - ahead).unwrap();
        // No end native.
        let renting = Renting(Arc::clone(&m.x_s), rent, ahead);
        let steps = priced(&m.chain, &[&renting], S, 1_000_000_000);
        let built = run(&[(&[&renting], &steps)], &m.chain, &req).unwrap();
        assert!(built.rent.deposited >= rent, "{ahead}");
        let payer = claims(&built)
            .into_iter()
            .find(|(account, _, _)| *account == TRADER)
            .unwrap();
        assert_eq!(
            payer,
            (TRADER, -in_swap, i64::MAX),
            "{ahead}: the payer's box"
        );

        // Native SOL in.
        let renting = Renting(Arc::clone(&m.curve), rent, ahead);
        let buy = priced(&m.chain, &[&renting], S, 1_000_000_000);
        let built = run(&[(&[&renting], &buy)], &m.chain, &req).unwrap();
        let seed = i64::try_from(buy[0].amount_in).unwrap();
        let source = claims(&built)
            .into_iter()
            .find(|(account, _, _)| *account == TRADER)
            .unwrap();
        assert_eq!(
            source,
            (TRADER, -seed - in_swap, -seed),
            "{ahead}: the source's box"
        );

        // Native SOL out.
        let sell = priced(&m.chain, &[&renting], C, buy[0].amount_out / 2);
        let built = run(&[(&[&renting], &sell)], &m.chain, &req).unwrap();
        let floor = i64::try_from(built.min_return).unwrap() - in_swap;
        let destination = claims(&built)
            .into_iter()
            .find(|(account, _, _)| *account == TRADER)
            .unwrap();
        assert_eq!(
            destination,
            (TRADER, floor, i64::MAX),
            "{ahead}: the destination's floor"
        );
        let net = sell[0].amount_out - (rent - ahead);
        assert_eq!(
            Some(rate(&built)),
            dad_wire::amt32::rate(net, sell[0].amount_in),
            "{ahead}: the rate"
        );

        // Native SOL to the coin and back: one account both ends, one box.
        let cycle = priced(&m.chain, &[&renting, &renting], S, 1_000_000_000);
        let built = run(&[(&[&renting, &renting], &cycle)], &m.chain, &req).unwrap();
        let seed = i64::try_from(cycle[0].amount_in).unwrap();
        let least = i64::try_from(built.min_return).unwrap();
        let boxes: Vec<_> = claims(&built)
            .into_iter()
            .filter(|(account, _, _)| *account == TRADER)
            .collect();
        assert_eq!(
            boxes,
            [(TRADER, least - seed - 2 * in_swap, i64::MAX)],
            "{ahead}: the cycle's box"
        );

        // A protected cycle cannot subtract that rent from its profit.
        let mut profitable = cycle;
        let profit = 1_000_000;
        profitable[1].amount_out = profitable[0].amount_in + profit;
        let strict = Request {
            min_profit: Some(profit),
            ..req
        };
        let built = run(&[(&[&renting, &renting], &profitable)], &m.chain, &strict).unwrap();
        let net = claims(&built)
            .into_iter()
            .find(|(account, _, _)| *account == TRADER)
            .unwrap();
        assert_eq!(net, (TRADER, i64::try_from(profit).unwrap(), i64::MAX));
    }
}

/// **A native leg that takes rent in its call is no leg before another.**
/// The curve's coin to native SOL, then that SOL to `X`: the curve's leg
/// pays the payer's lamports and takes its rent from them in the same
/// call, so it delivers the next leg that rent less than its step, and
/// the step after it was priced on the whole. The build declines it while
/// any of the rent is taken in the swap; paid all ahead, in the leg's
/// `before`, it builds. Last in the route the same leg builds, its rent
/// lowering the floor (above).
#[test]
fn a_native_leg_that_takes_rent_in_its_call_is_no_leg_before_another() {
    let m = market();
    let deploy = deploy();
    let facts = Facts(Vec::new());
    let req = request(&deploy, &facts);
    let rent = 1_000_000u64;
    for ahead in [0, 1, rent - 1, rent] {
        let renting = Renting(Arc::clone(&m.curve), rent, ahead);
        let buy = priced(&m.chain, &[&renting], S, 1_000_000_000);
        let pools: [&dyn Pool; 2] = [&renting, &*m.x_s];
        let steps = priced(&m.chain, &pools, C, buy[0].amount_out / 2);
        let built = run(&[(&pools, &steps)], &m.chain, &req);
        if ahead < rent {
            assert_eq!(
                built.err(),
                Some(Declined::Unbuildable(
                    "a native leg takes rent in its call before another leg"
                )),
                "{ahead}"
            );
        } else {
            assert!(built.is_ok(), "{ahead}: {:?}", built.err());
        }
        // Last, it builds.
        let alone = priced(&m.chain, &[&renting], C, buy[0].amount_out / 2);
        assert!(
            run(&[(&[&renting], &alone)], &m.chain, &req).is_ok(),
            "{ahead}"
        );
    }
}
