//! **Several routes in one transaction**, on the kit's made-up venues: each
//! route its own `swap` instruction, read back as the program reads it;
//! what goes around the two, once; the compute and the amounts of both;
//! and every split the build declines, each with its word.

use std::sync::Arc;

use dad_assembler::{
    build, BuildScratch, BuildShape, Built, Declined, Deploy, Fact, Fee, Form, Planned,
    PlannedStep, Priority, Request, WalletFacts,
};
use dad_search::route::Step;
use dad_testkit::accounts::{address, Chain};
use dad_testkit::curve::CurveSpec;
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_CURVE, KIT_VAULTS};
use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda;
use dad_tx::budget::{compute_limit, Creation, LegUnits};
use dad_tx::wire::Version;
use dad_venue::{Accounts, Address, Decline, Instruction, Mode, Pool, Query, Venue, Walk};
use dad_wire::admin::Params;
use dad_wire::config::{ConfigMut, CANONICAL_T22_DENIED, CONFIG_LEN};
use dad_wire::consts::PROGRAM_ID;
use dad_wire::wire::parse;

const TRADER: Address = address("split trader");
const ANOTHER: Address = address("split another wallet");
const X: Address = address("split coin x");
const Y: Address = address("split coin y");
const RENT: u64 = 6_960;

/// What a request knows of the wallet's accounts: what it lists, and
/// nothing of the others.
struct Facts(Vec<(Address, Fact)>);

impl WalletFacts for Facts {
    fn fact(&self, account: &Address) -> Fact {
        self.0
            .iter()
            .find(|(key, _)| key == account)
            .map_or(Fact::NotKnown, |(_, fact)| *fact)
    }
}

/// A deploy whose config has a row for each of `venues`, as its admin
/// writes them from the modules' own rows.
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

/// Pools of the kit: two of X against wrapped SOL, one of Y against
/// wrapped SOL and one of X against Y.
struct Market {
    chain: Chain,
    one: Arc<dyn Pool>,
    two: Arc<dyn Pool>,
    three: Arc<dyn Pool>,
    sol_y: Arc<dyn Pool>,
    y_x: Arc<dyn Pool>,
}

fn open(chain: &mut Chain, spec: VaultsSpec) -> Arc<dyn Pool> {
    spec.put(chain);
    KIT_VAULTS.open(&spec.candidate(), chain).unwrap()
}

fn market() -> Market {
    let mut chain = Chain::new();
    let e12 = 1_000_000_000_000;
    let mut pool = |key: &str, base, quote, held| {
        open(&mut chain, VaultsSpec::new(address(key), base, quote, held))
    };
    let one = pool("split pool one", X, WRAPPED_SOL_MINT, [4 * e12, e12]);
    let two = pool("split pool two", X, WRAPPED_SOL_MINT, [3 * e12, e12]);
    let three = pool("split pool three", X, WRAPPED_SOL_MINT, [5 * e12, e12]);
    let sol_y = pool("split pool sol y", Y, WRAPPED_SOL_MINT, [2 * e12, e12]);
    let y_x = pool("split pool y x", X, Y, [2 * e12, e12]);
    Market {
        chain,
        one,
        two,
        three,
        sol_y,
        y_x,
    }
}

/// The steps of a route through `pools` from `input`, exact in for
/// `amount`.
fn route(chain: &Chain, pools: &[&dyn Pool], input: Address, amount: u64) -> Vec<Step> {
    let (mut input, mut amount) = (input, amount);
    let mut steps = Vec::new();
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
            .unwrap();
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
        blockhash: Some([7; 32]),
        wallet,
        clock: &CLOCK,
        rent: RENT,
    }
}

fn planned<'a>(
    pools: &[&'a dyn Pool],
    accounts: &'a dyn Accounts,
    steps: &'a [Step],
) -> Vec<PlannedStep<'a>> {
    pools
        .iter()
        .zip(steps)
        .map(|(pool, step)| PlannedStep {
            pool: *pool,
            accounts,
            step,
        })
        .collect()
}

fn split(
    a: &[PlannedStep<'_>],
    b: &[PlannedStep<'_>],
    req: &Request<'_>,
) -> Result<Built, Declined> {
    let routes = [
        Planned {
            steps: a,
            share_bps: 6_000,
        },
        Planned {
            steps: b,
            share_bps: 4_000,
        },
    ];
    build(&routes, req, &mut BuildScratch::new())
}

fn one(steps: &[PlannedStep<'_>], req: &Request<'_>) -> Built {
    let routes = [Planned {
        steps,
        share_bps: 10_000,
    }];
    build(&routes, req, &mut BuildScratch::new()).unwrap()
}

fn ata(owner: &Address, mint: &Address) -> Address {
    pda::ata(owner, &TOKEN_PROGRAM, mint).unwrap()
}

fn creates(ix: &Instruction) -> Option<Address> {
    (ix.program_id == ASSOCIATED_TOKEN_PROGRAM).then(|| ix.accounts[1].pubkey)
}

/// Every claim of a swap instruction, as `(account, lo, hi)`.
fn claims_of(ix: &Instruction) -> Vec<(Address, i64, i64)> {
    let view = parse(&ix.data, ix.accounts.len()).unwrap();
    view.claims()
        .map(|claim| {
            (
                ix.accounts[usize::from(claim.acct_ix)].pubkey,
                claim.lo,
                claim.hi,
            )
        })
        .collect()
}

/// **A split is two `swap` instructions, each its route alone**: each
/// seeds its own share and holds its own floor, and is the instruction a
/// route alone would be. Around them, once each: the trader's accounts
/// created, the first route's first; one wrap of both shares; the close
/// of the wrapped account. The compute limit counts both routes' legs,
/// both instructions' own compute and every creation once; the amounts
/// are the sums, the floor the sum of the two floors.
#[test]
fn a_split_is_two_swap_instructions_each_its_route_alone() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let req = request(&deploy, &facts);
    let a = route(&m.chain, &[&*m.one], WRAPPED_SOL_MINT, 600_000_000);
    let b = route(
        &m.chain,
        &[&*m.sol_y, &*m.y_x],
        WRAPPED_SOL_MINT,
        400_000_000,
    );
    let (pa, pb) = (
        planned(&[&*m.one], &m.chain, &a),
        planned(&[&*m.sol_y, &*m.y_x], &m.chain, &b),
    );
    let built = split(&pa, &pb, &req).unwrap();
    assert_eq!(
        (built.form, built.shape, built.spends_threshold),
        (Form::Route, BuildShape::TokenExactInSplit, false)
    );
    assert_eq!(built.swaps.len(), 2);
    let ixs = &built.instructions;
    let (sa, sb) = (
        &ixs[usize::from(built.swaps[0])],
        &ixs[usize::from(built.swaps[1])],
    );
    // Each instruction is its route's, as it would be alone.
    let alone_a = one(&pa, &req);
    let alone_b = one(&pb, &req);
    assert_eq!(*sa, alone_a.instructions[usize::from(alone_a.swaps[0])]);
    assert_eq!(*sb, alone_b.instructions[usize::from(alone_b.swaps[0])]);
    let (wrapped, x, y) = (
        ata(&TRADER, &WRAPPED_SOL_MINT),
        ata(&TRADER, &X),
        ata(&TRADER, &Y),
    );
    let floor = |out: u64| dad_venue::min_out(out, 50) as i64;
    assert_eq!(
        claims_of(sa),
        [
            (wrapped, -600_000_000, -600_000_000),
            (x, floor(a[0].amount_out), i64::MAX),
            (TRADER, 0, i64::MAX),
        ]
    );
    assert_eq!(
        claims_of(sb),
        [
            (wrapped, -400_000_000, -400_000_000),
            (x, floor(b[1].amount_out), i64::MAX),
            (TRADER, 0, i64::MAX),
            (y, 0, i64::MAX),
        ]
    );
    // Around: each account created once, the first route's first; one
    // wrap of both shares; the two swaps; one close of the wrapped SOL.
    let made: Vec<Address> = ixs.iter().filter_map(creates).collect();
    assert_eq!(made, [wrapped, x, y]);
    assert_eq!(
        ixs[3],
        dad_tx::ix::transfer(&TRADER, &wrapped, 1_000_000_000)
    );
    assert_eq!(ixs[4], dad_tx::ix::sync_native(&TOKEN_PROGRAM, &wrapped));
    assert_eq!((built.swaps[0], built.swaps[1]), (5, 6));
    assert_eq!(
        ixs[7],
        dad_tx::ix::close_account(&TOKEN_PROGRAM, &wrapped, &TRADER, &TRADER)
    );
    assert_eq!(ixs.len(), 8, "{ixs:#?}");
    // The amounts of both, and the floor of each.
    assert_eq!(
        (built.amount_in, built.max_amount_in),
        (1_000_000_000, 1_000_000_000)
    );
    assert_eq!(built.amount_out, a[0].amount_out + b[1].amount_out);
    assert_eq!(built.min_return, alone_a.min_return + alone_b.min_return);
    // The compute: the three legs, the two instructions' own, the three
    // creations, and a fifth over the sum.
    let mut units: Vec<LegUnits> = Vec::new();
    for (pools, steps) in [(vec![&*m.one], &a), (vec![&*m.sol_y, &*m.y_x], &b)] {
        for (pool, step) in pools.iter().zip(steps.iter()) {
            units.push(LegUnits::Model(leg_units(*pool, &m.chain, step)));
        }
    }
    // Each guarded instruction reads those after it, counted at the most
    // closes the two routes may have (one leg and two: 2 + 3): the first
    // the second swap and those, the second those.
    for (swap, after) in [(sa, 6), (sb, 5)] {
        units.push(LegUnits::Model(envelope(swap, after, &m.chain, &deploy)));
    }
    let creations: Vec<Creation> = [WRAPPED_SOL_MINT, X, Y]
        .iter()
        .map(|mint| Creation::Funded {
            bump: pda::ata_with_bump(&TRADER, &TOKEN_PROGRAM, mint).unwrap().1,
            token_program: TOKEN_PROGRAM,
        })
        .collect();
    assert_eq!(
        built.compute_units,
        compute_limit(&units, &creations).unwrap().0
    );
    // A transaction is written, within its bytes.
    let bytes = built.transaction.as_ref().unwrap();
    assert!(bytes.len() <= 4_096);
}

/// What a step's leg is declared at, built for the trader.
fn leg_units(pool: &dyn Pool, chain: &Chain, step: &Step) -> u32 {
    let req = dad_venue::LegReq {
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
    };
    pool.leg(&req, chain, &CLOCK).unwrap().compute_units
}

/// The `swap` instruction's own compute, on the lengths the chain holds.
fn envelope(swap: &Instruction, after: usize, chain: &Chain, deploy: &Deploy) -> u32 {
    let len = |key: &Address| {
        if *key == deploy.config {
            return Some(deploy.config_data.len());
        }
        match chain.get(key) {
            dad_venue::Held::Present(account) => Some(account.data.len()),
            _ => None,
        }
    };
    let mint = |key: &Address| match chain.get(key) {
        dad_venue::Held::Present(account) => {
            Some((account.owner, dad_wire::budget::tlv_entries(&account.data)))
        }
        _ => None,
    };
    dad_assembler::envelope_units(swap, after, &len, &mint)
}

/// **A split is exact in, and the integrator's fee is taken route by
/// route**: an exact-out split is `exact_out_shape`, the word a client has
/// always read for it. With a fee, each route's `swap` instruction takes
/// it, at its measure and on its side, into the one fee account, created
/// once; a quote that priced the fee on the input gave each route the
/// least deposit that leaves its first step its input, and a sum of
/// deposits other than the routes' is `platform_fee`.
#[test]
fn a_split_is_exact_in_and_takes_its_fee_route_by_route() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let a = route(&m.chain, &[&*m.one], WRAPPED_SOL_MINT, 600_000_000);
    let b = route(&m.chain, &[&*m.two], WRAPPED_SOL_MINT, 400_000_000);
    let (pa, pb) = (
        planned(&[&*m.one], &m.chain, &a),
        planned(&[&*m.two], &m.chain, &b),
    );
    let exact_out = Request {
        mode: Mode::ExactOut,
        ..request(&deploy, &facts)
    };
    let declined = split(&pa, &pb, &exact_out).unwrap_err();
    assert_eq!(
        declined,
        Declined::Leg {
            route: 0,
            step: 0,
            why: Decline::ExactOutShape("a split is exact-in only"),
        }
    );
    assert_eq!(declined.label(), "exact_out_shape");
    let wallet = address("split integrator");
    let gross = |bps: u64, first: u64| ((first - 1) * 10_000) / (10_000 - bps) + 1;
    for (bps, on_input) in [(30u16, true), (30, false), (1, true)] {
        let priced = if on_input {
            gross(u64::from(bps), 600_000_000) + gross(u64::from(bps), 400_000_000)
        } else {
            1_000_000_000
        };
        for priced in [None, Some(priced)] {
            let fee = Request {
                fee: Some(Fee {
                    wallet,
                    bps,
                    on_input,
                    priced,
                }),
                ..request(&deploy, &facts)
            };
            let built = split(&pa, &pb, &fee).unwrap();
            assert_eq!(built.shape, BuildShape::TokenExactInSplit);
            let mint = if on_input { WRAPPED_SOL_MINT } else { X };
            let account = ata(&wallet, &mint);
            for at in built.swaps.iter() {
                let ix = &built.instructions[usize::from(*at)];
                let view = parse(&ix.data, ix.accounts.len()).unwrap();
                assert!(view.fee_present() && view.fee_on_input() == on_input);
                assert_eq!(view.fee_bps(), bps);
                assert_eq!(ix.accounts[usize::from(view.fee_acct_ix())].pubkey, account);
            }
            let created = built
                .instructions
                .iter()
                .filter(|ix| creates(ix) == Some(account))
                .count();
            assert_eq!(created, 1, "{bps} {on_input}");
        }
        let off = Request {
            fee: Some(Fee {
                wallet,
                bps,
                on_input,
                priced: Some(priced + 1),
            }),
            ..request(&deploy, &facts)
        };
        assert_eq!(
            split(&pa, &pb, &off).map(|b| b.shape).unwrap_err().label(),
            "platform_fee",
            "{bps} {on_input}"
        );
    }
    let nothing = Request {
        fee: Some(Fee {
            wallet,
            bps: 0,
            on_input: true,
            priced: None,
        }),
        ..request(&deploy, &facts)
    };
    assert_eq!(
        split(&pa, &pb, &nothing).unwrap().shape,
        BuildShape::TokenExactInSplit
    );
}

/// **Up to four routes are a split, and more nothing.** Three routes on
/// three pools of the pair: three `swap` instructions, each seeding its
/// own share, the amounts the sums. Five routes are `unbuildable`.
#[test]
fn three_routes_are_three_swap_instructions_and_five_nothing() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let req = request(&deploy, &facts);
    let amounts = [500_000_000, 300_000_000, 200_000_000];
    let pools = [&*m.one, &*m.two, &*m.three];
    let steps: Vec<Vec<Step>> = pools
        .iter()
        .zip(amounts)
        .map(|(pool, amount)| route(&m.chain, &[*pool], WRAPPED_SOL_MINT, amount))
        .collect();
    let plans: Vec<Vec<PlannedStep<'_>>> = pools
        .iter()
        .zip(&steps)
        .map(|(pool, steps)| planned(&[*pool], &m.chain, steps))
        .collect();
    let routes: Vec<Planned<'_>> = plans
        .iter()
        .zip([5_000, 3_000, 2_000])
        .map(|(steps, share_bps)| Planned { steps, share_bps })
        .collect();
    let built = build(&routes, &req, &mut BuildScratch::new()).unwrap();
    assert_eq!(built.shape, BuildShape::TokenExactInSplit);
    assert_eq!(built.swaps.len(), 3);
    let paid: u64 = steps.iter().map(|s| s[0].amount_out).sum();
    assert_eq!((built.amount_in, built.amount_out), (1_000_000_000, paid));
    for (at, amount) in built.swaps.iter().zip(amounts) {
        let ix = &built.instructions[usize::from(*at)];
        let seed = i64::try_from(amount).unwrap();
        assert!(claims_of(ix)
            .iter()
            .any(|(_, lo, hi)| (*lo, *hi) == (-seed, -seed)));
    }
    let five: Vec<Planned<'_>> = (0..5).map(|_| routes[0]).collect();
    assert_eq!(
        build(&five, &req, &mut BuildScratch::new())
            .unwrap_err()
            .label(),
        "unbuildable"
    );
}

/// **Both routes of a split start from the input and end on the output**:
/// two routes to two outputs are no split.
#[test]
fn the_two_routes_share_their_ends() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let a = route(&m.chain, &[&*m.one], WRAPPED_SOL_MINT, 600_000_000);
    let b = route(&m.chain, &[&*m.sol_y], WRAPPED_SOL_MINT, 400_000_000);
    let (pa, pb) = (
        planned(&[&*m.one], &m.chain, &a),
        planned(&[&*m.sol_y], &m.chain, &b),
    );
    assert_eq!(
        split(&pa, &pb, &request(&deploy, &facts)).unwrap_err(),
        Declined::Wire("split routes do not share their boundary mints")
    );
}

/// **No leg of a split moves native SOL**: a curve that takes the
/// buyer's own lamports beside a pool that takes wrapped SOL is declined,
/// as the two instructions would both measure the payer's lamports.
#[test]
fn a_split_route_on_native_sol_is_declined() {
    let mut m = market();
    let curve = CurveSpec::new(X);
    curve.put(&mut m.chain);
    let curve = KIT_CURVE.open(&curve.candidate(), &m.chain).unwrap();
    let deploy = deploy(&[&KIT_VAULTS, &KIT_CURVE]);
    let facts = Facts(Vec::new());
    let a = route(&m.chain, &[&*m.one], WRAPPED_SOL_MINT, 600_000_000);
    let b = route(&m.chain, &[&*curve], WRAPPED_SOL_MINT, 400_000_000);
    assert_eq!(b[0].output, X);
    let (pa, pb) = (
        planned(&[&*m.one], &m.chain, &a),
        planned(&[&*curve], &m.chain, &b),
    );
    assert_eq!(
        split(&pa, &pb, &request(&deploy, &facts)).unwrap_err(),
        Declined::Wire("a split route has a native leg")
    );
    // Each route alone builds.
    one(&pa, &request(&deploy, &facts));
    one(&pb, &request(&deploy, &facts));
}

/// **No account one route writes is named by the other, but the
/// wallet's**: two pools that are two accounts but write one vault are
/// declined with the vault (`shared_account`), since the second route was
/// priced on what the first moves. Where the vaults are their own, the
/// same split builds: the wallet's accounts the two share are the
/// program's to measure again for each.
#[test]
fn an_account_both_routes_write_is_declined() {
    let mut m = market();
    let e12 = 1_000_000_000_000u64;
    let mut twin = VaultsSpec::new(
        address("split pool twin"),
        X,
        WRAPPED_SOL_MINT,
        [3 * e12, e12],
    );
    // The twin writes the first pool's vault of X as its own.
    let one_state = dad_testkit::vaults::VaultsState::decode(
        &match m.chain.get(&m.one.key()) {
            dad_venue::Held::Present(account) => account,
            _ => unreachable!(),
        }
        .data,
    )
    .unwrap();
    twin.state.base_vault = one_state.base_vault;
    twin.put(&mut m.chain);
    let twin = KIT_VAULTS.open(&twin.candidate(), &m.chain).unwrap();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let a = route(&m.chain, &[&*m.one], WRAPPED_SOL_MINT, 600_000_000);
    let b = route(&m.chain, &[&*twin], WRAPPED_SOL_MINT, 400_000_000);
    let (pa, pb) = (
        planned(&[&*m.one], &m.chain, &a),
        planned(&[&*twin], &m.chain, &b),
    );
    assert_ne!(m.one.key(), twin.key());
    let declined = split(&pa, &pb, &request(&deploy, &facts)).unwrap_err();
    assert_eq!(declined, Declined::SharedAccount(one_state.base_vault));
    assert_eq!(declined.label(), "shared_account");
    // The other way round, the same vault.
    assert_eq!(
        split(&pb, &pa, &request(&deploy, &facts)).unwrap_err(),
        Declined::SharedAccount(one_state.base_vault)
    );
    // Two pools with vaults of their own split.
    let c = route(&m.chain, &[&*m.two], WRAPPED_SOL_MINT, 400_000_000);
    let pc = planned(&[&*m.two], &m.chain, &c);
    assert!(split(&pa, &pc, &request(&deploy, &facts)).is_ok());
}

/// **A split pays the trader**: the account another recipient is paid
/// into is written by both routes and is not the payer's, and the split is
/// declined with it.
#[test]
fn a_split_to_another_wallet_is_declined_with_its_account() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let a = route(&m.chain, &[&*m.one], WRAPPED_SOL_MINT, 600_000_000);
    let b = route(&m.chain, &[&*m.two], WRAPPED_SOL_MINT, 400_000_000);
    let (pa, pb) = (
        planned(&[&*m.one], &m.chain, &a),
        planned(&[&*m.two], &m.chain, &b),
    );
    let another = Request {
        recipient: ANOTHER,
        ..request(&deploy, &facts)
    };
    assert_eq!(
        split(&pa, &pb, &another).unwrap_err(),
        Declined::SharedAccount(ata(&ANOTHER, &X))
    );
    one(&pa, &another);
}

/// **A leg's decline names its route**: the second route's step is route
/// 1, as an answer says which leg did not build.
#[test]
fn a_legs_decline_names_its_route() {
    let mut m = market();
    let e12 = 1_000_000_000_000u64;
    let stopped = VaultsSpec::new(
        address("split pool stopped"),
        X,
        WRAPPED_SOL_MINT,
        [3 * e12, e12],
    );
    let quoted = open(&mut m.chain, stopped);
    let b = route(&m.chain, &[&*quoted], WRAPPED_SOL_MINT, 400_000_000);
    // The pool stops after its quote.
    let stopped = open(&mut m.chain, stopped.stopped(true));
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let a = route(&m.chain, &[&*m.one], WRAPPED_SOL_MINT, 600_000_000);
    let (pa, pb) = (
        planned(&[&*m.one], &m.chain, &a),
        planned(&[&*stopped], &m.chain, &b),
    );
    assert!(matches!(
        split(&pa, &pb, &request(&deploy, &facts)).unwrap_err(),
        Declined::Leg {
            route: 1,
            step: 0,
            ..
        }
    ));
    assert!(matches!(
        split(&pb, &pa, &request(&deploy, &facts)).unwrap_err(),
        Declined::Leg {
            route: 0,
            step: 0,
            ..
        }
    ));
}

/// **A split folded into one `JIT` group is serialized again**: the
/// group's transaction, written for the request's blockhash and version,
/// holds the one folded `swap` instruction in place of the two, where the
/// split held the two.
#[test]
fn a_folded_split_has_its_transaction_written_again() {
    use dad_venue::{JitRead, JitReads};
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let req = request(&deploy, &facts);
    let a = route(&m.chain, &[&*m.one], WRAPPED_SOL_MINT, 600_000_000);
    let b = route(&m.chain, &[&*m.two], WRAPPED_SOL_MINT, 400_000_000);
    let (pa, pb) = (
        planned(&[&*m.one], &m.chain, &a),
        planned(&[&*m.two], &m.chain, &b),
    );
    let built = split(&pa, &pb, &req).unwrap();
    assert_eq!(built.swaps.len(), 2);
    assert!(built.transaction.is_some());
    // Kernel 1 on each pool's two vaults: the input's (wrapped SOL), the
    // output's (X), each a token account's amount.
    let reads = |pool: &Arc<dyn Pool>| JitReads {
        bins: None,
        fee_in_ppm: 3_000,
        fee_out_ppm: 0,
        input: vec![JitRead {
            account: ata(&pool.key(), &WRAPPED_SOL_MINT),
            neg: false,
            off: 64,
            signed: false,
        }],
        output: vec![JitRead {
            account: ata(&pool.key(), &X),
            neg: false,
            off: 64,
            signed: false,
        }],
        cl: None,
        curve: None,
    };
    let group = dad_assembler::jit::fold(&built, &[reads(&m.one), reads(&m.two)], 2, None).unwrap();
    assert_eq!(group.swaps.len(), 1);
    assert_eq!(group.transaction, None, "fold does not know the blockhash");
    let bytes = dad_assembler::jit::transaction(&group, &req)
        .unwrap()
        .expect("a request with a blockhash has bytes");
    let again = dad_tx::wire::v1(&TRADER, &group.instructions, &[7; 32], &group.config)
        .unwrap()
        .into_bytes();
    assert_eq!(bytes, again);
    assert_ne!(Some(bytes), built.transaction);
    let without = Request {
        blockhash: None,
        ..request(&deploy, &facts)
    };
    assert_eq!(
        dad_assembler::jit::transaction(&group, &without).unwrap(),
        None
    );
}

/// **A route whose venue minimum the program does not set is no
/// candidate**: where the config's row admits no `HOP_MIN_OUT`, the step
/// keeps the minimum its route was built with, and a share under the
/// route's amount would be refused by the venue. The split does not fold.
#[test]
fn a_route_without_its_minimum_patched_is_not_folded() {
    use dad_venue::{JitRead, JitReads};
    use dad_wire::encode::SwapBuilder;
    use dad_wire::wire::{PatchSource, SwapView};
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let req = request(&deploy, &facts);
    let a = route(&m.chain, &[&*m.one], WRAPPED_SOL_MINT, 600_000_000);
    let b = route(&m.chain, &[&*m.two], WRAPPED_SOL_MINT, 400_000_000);
    let (pa, pb) = (
        planned(&[&*m.one], &m.chain, &a),
        planned(&[&*m.two], &m.chain, &b),
    );
    let built = split(&pa, &pb, &req).unwrap();
    let reads = |pool: &Arc<dyn Pool>| JitReads {
        bins: None,
        fee_in_ppm: 3_000,
        fee_out_ppm: 0,
        input: vec![JitRead {
            account: ata(&pool.key(), &WRAPPED_SOL_MINT),
            neg: false,
            off: 64,
            signed: false,
        }],
        output: vec![JitRead {
            account: ata(&pool.key(), &X),
            neg: false,
            off: 64,
            signed: false,
        }],
        cl: None,
        curve: None,
    };
    let both = [reads(&m.one), reads(&m.two)];
    assert!(dad_assembler::jit::fold(&built, &both, 2, None).is_ok());
    // The second route's minimum, as a row that admits no patch of it
    // leaves it.
    let mut fixed = built.clone();
    let at = usize::from(fixed.swaps[1]);
    let ix = &fixed.instructions[at];
    let view = SwapView::parse(&ix.data, ix.accounts.len()).unwrap();
    let mut builder = SwapBuilder::from_view(&view);
    builder.steps[0]
        .patches
        .retain(|p| p.source != PatchSource::HopMinOut);
    let data = builder.try_build(ix.accounts.len()).unwrap();
    fixed.instructions[at].data = data;
    assert!(dad_assembler::jit::fold(&fixed, &both, 2, None).is_err());
}

/// **What a group's compute past its split's costs, in output atoms**: the
/// units it declares more at the price a unit the transaction pays, at the
/// split's quote where the input is wrapped SOL, as lamports where the
/// output is; nothing where the priority is a total; none where neither
/// side is SOL.
#[test]
fn a_groups_extra_compute_costs_its_price_a_unit() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let req = request(&deploy, &facts);
    let a = route(&m.chain, &[&*m.one], WRAPPED_SOL_MINT, 600_000_000);
    let b = route(&m.chain, &[&*m.two], WRAPPED_SOL_MINT, 400_000_000);
    let (pa, pb) = (
        planned(&[&*m.one], &m.chain, &a),
        planned(&[&*m.two], &m.chain, &b),
    );
    let mut split = split(&pa, &pb, &req).unwrap();
    let mut group = split.clone();
    group.compute_units = split.compute_units + 500_000;
    split.priority_micro_lamports = 10_000;
    // 500,000 units at 10,000 millionths: 5,000 lamports.
    assert_eq!(
        dad_assembler::jit::compute_cost_out(&group, &split, &X, &WRAPPED_SOL_MINT),
        Some(5_000)
    );
    let want = (5_000u128 * u128::from(split.amount_out) / u128::from(split.amount_in)) as u64;
    assert_eq!(
        dad_assembler::jit::compute_cost_out(&group, &split, &WRAPPED_SOL_MINT, &X),
        Some(want)
    );
    assert_eq!(
        dad_assembler::jit::compute_cost_out(&group, &split, &X, &Y),
        None
    );
    split.priority_micro_lamports = 0;
    assert_eq!(
        dad_assembler::jit::compute_cost_out(&group, &split, &X, &Y),
        Some(0)
    );
}
