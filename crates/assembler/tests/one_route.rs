//! **One route built**, on the kit's made-up venues: what the `swap`
//! program is handed, read back as the program reads it; what goes before
//! and after it; a step sent alone; the exact-out head; the fee, the tip
//! and another recipient.

use std::sync::Arc;

use dad_assembler::{
    build, BuildScratch, BuildShape, Built, Declined, Deploy, Fact, Fee, Form, Planned,
    PlannedStep, Priority, Request, Tip, WalletFacts,
};
use dad_search::route::Step;
use dad_testkit::accounts::{address, Chain};
use dad_testkit::vaults::{VaultsSpec, PROGRAM as VAULTS_PROGRAM};
use dad_testkit::{CLOCK, KIT_VAULTS, VAULTS_ID};
use dad_token::address::{
    ASSOCIATED_TOKEN_PROGRAM, INSTRUCTIONS_SYSVAR, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM,
    TOKEN_PROGRAM, WRAPPED_SOL_MINT,
};
use dad_token::pda;
use dad_tx::exact_out::pin;
use dad_tx::wire::Version;
use dad_venue::{
    max_in, Accounts, Address, Clock, Decline, Info, Instruction, Kept, Leg, LegReq, Mode, Pair,
    Pool, Query, Quoted, Refusal, SignerBound, Venue, Walk,
};
use dad_wire::admin::Params;
use dad_wire::config::{ConfigMut, CANONICAL_T22_DENIED, CONFIG_LEN};
use dad_wire::consts::PROGRAM_ID;
use dad_wire::wire::{parse, Claim, PatchSource, StepKind};

const TRADER: Address = address("trader");
const ANOTHER: Address = address("another wallet");
const FEES: Address = address("integrator");
const X: Address = address("coin x");
const Y: Address = address("coin y");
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

/// The parameters of a deploy as the program's reference config has
/// them: the fee's and the slack's ceilings at the program's own, no flag,
/// the reference Token-2022 mask.
fn params() -> Params {
    Params {
        fee_authority: address("admin").to_bytes(),
        max_fee_bps: 1_000,
        max_slack_bps: 10_000,
        flags: 0,
        t22_denied_ext: CANONICAL_T22_DENIED,
    }
}

/// **A deploy whose config has a row for each of `venues`**, at slots in
/// that order, as its admin writes them from the modules' own rows.
fn deploy(venues: &[&dyn Venue]) -> Deploy {
    deploy_with(venues, &params())
}

/// [`deploy`] with parameters of its own.
fn deploy_with(venues: &[&dyn Venue], params: &Params) -> Deploy {
    let (config, bump) = dad_wire::pda::config_pda(&PROGRAM_ID);
    let mut data = vec![0u8; CONFIG_LEN];
    let mut written = ConfigMut::new(&mut data).unwrap();
    written.init(&address("admin").to_bytes(), bump);
    written.set_params(params);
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

/// Two pools of the kit: X against wrapped SOL, and Y against X.
struct Market {
    chain: Chain,
    sol_x: Arc<dyn Pool>,
    x_y: Arc<dyn Pool>,
}

fn market() -> Market {
    let mut chain = Chain::new();
    let one = VaultsSpec::new(
        address("pool x/sol"),
        X,
        WRAPPED_SOL_MINT,
        [4_000_000_000_000, 1_000_000_000_000],
    );
    let two = VaultsSpec::new(
        address("pool y/x"),
        Y,
        X,
        [900_000_000_000, 3_000_000_000_000],
    );
    one.put(&mut chain);
    two.put(&mut chain);
    let sol_x = KIT_VAULTS.open(&one.candidate(), &chain).unwrap();
    let x_y = KIT_VAULTS.open(&two.candidate(), &chain).unwrap();
    Market { chain, sol_x, x_y }
}

/// A step priced on `pool`: `amount` of `input` in (exact-in) or of the
/// other mint out (exact-out).
fn step(pool: &dyn Pool, accounts: &dyn Accounts, input: Address, amount: u64, mode: Mode) -> Step {
    let quoted = pool
        .quote(&Query {
            accounts,
            clock: &CLOCK,
            input,
            amount,
            mode,
            walk: Walk::WIDEST,
        })
        .unwrap();
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    Step {
        pool: pool.key(),
        input,
        output: pool.pair().other(&input).unwrap().mint,
        amount_in,
        amount_out,
        fee_amount: quoted.fee_amount,
        fee_mint: quoted.fee_mint,
        walk: Walk::WIDEST,
        walk_steps: quoted.walk_steps,
        ..Step::default()
    }
}

/// SOL to X to Y, exact-in.
fn two_steps(m: &Market, amount: u64) -> [Step; 2] {
    let first = step(&*m.sol_x, &m.chain, WRAPPED_SOL_MINT, amount, Mode::ExactIn);
    let second = step(&*m.x_y, &m.chain, X, first.amount_out, Mode::ExactIn);
    [first, second]
}

/// SOL to X to Y, exact-out of `amount` of Y.
fn two_steps_out(m: &Market, amount: u64) -> [Step; 2] {
    let second = step(&*m.x_y, &m.chain, X, amount, Mode::ExactOut);
    let first = step(
        &*m.sol_x,
        &m.chain,
        WRAPPED_SOL_MINT,
        second.amount_in,
        Mode::ExactOut,
    );
    [first, second]
}

fn request<'a>(deploy: &'a Deploy, wallet: &'a dyn WalletFacts, mode: Mode) -> Request<'a> {
    Request {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        mode,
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

fn run(steps: &[PlannedStep<'_>], req: &Request<'_>) -> Result<Built, Declined> {
    let routes = [Planned {
        steps,
        share_bps: 10_000,
    }];
    build(&routes, req, &mut BuildScratch::new())
}

fn ata(owner: &Address, mint: &Address) -> Address {
    pda::ata(owner, &TOKEN_PROGRAM, mint).unwrap()
}

fn swap_of(built: &Built) -> &Instruction {
    &built.instructions[usize::from(built.swaps[0])]
}

/// Every claim of the swap instruction, as `(account, lo, hi, flags)`.
fn claims_of(ix: &Instruction) -> Vec<(Address, i64, i64, u8)> {
    let view = parse(&ix.data, ix.accounts.len()).unwrap();
    view.claims()
        .map(|claim: Claim| {
            (
                ix.accounts[usize::from(claim.acct_ix)].pubkey,
                claim.lo,
                claim.hi,
                claim.cflags,
            )
        })
        .collect()
}

/// Whether an instruction is the associated token program's creation of
/// `account`.
fn creates(ix: &Instruction, account: &Address) -> bool {
    ix.program_id == ASSOCIATED_TOKEN_PROGRAM && ix.accounts[1].pubkey == *account
}

/// Whether an instruction closes the token account `account`.
fn closes(ix: &Instruction, account: &Address) -> bool {
    ix.program_id == TOKEN_PROGRAM && ix.data == [9] && ix.accounts[0].pubkey == *account
}

/// **A route of two steps, read back as the program reads it.** The wire
/// parses; the header seeds the deposit and carries the slippage; each
/// step invokes its venue at its row's slot, from the account the leg
/// takes from to the one it pays, with the input patched where the leg
/// says and the floor where the row admits one, at the quote's rate; the
/// claims are the source's exact spend, the destination's floor, the
/// payer's lamports and the account in the middle, and only the payer
/// signs, in the instruction and in the message. Around it: the trader's
/// token accounts created, the wrap of the deposit, and the input's
/// wrapped account closed after; no tip.
#[test]
fn a_route_reads_back_as_the_program_reads_it() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    let req = request(&deploy, &facts, Mode::ExactIn);
    let built = run(&plan, &req).unwrap();
    assert_eq!(
        (built.form, built.shape, built.spends_threshold),
        (Form::Route, BuildShape::TokenExactIn, false)
    );
    let swap = swap_of(&built);
    assert_eq!(swap.program_id, deploy.program);
    let view = parse(&swap.data, swap.accounts.len()).unwrap();
    assert_eq!(view.amount_in(), steps[0].amount_in);
    assert_eq!(view.slack_budget_bps(), 50);
    assert_eq!(view.deadline_unix(), u32::MAX);
    assert!(!view.fee_present());

    // Only the payer signs: in the instruction, and in the message.
    assert!(swap.accounts[0].is_signer && swap.accounts[0].pubkey == TRADER);
    assert!(swap.accounts[1..].iter().all(|meta| !meta.is_signer));
    assert!(!swap.accounts[1].is_writable);
    assert_eq!(swap.accounts[1].pubkey, deploy.config);
    assert_eq!(dad_tx::message::signers(&TRADER, &built.instructions), 1);

    // The steps: the venue at its slot, the legs' own accounts, the
    // patches, the quote's rate.
    let key = |at: u8| swap.accounts[usize::from(at)].pubkey;
    let wrapped = ata(&TRADER, &WRAPPED_SOL_MINT);
    let (middle, out) = (ata(&TRADER, &X), ata(&TRADER, &Y));
    let walked: Vec<_> = view.steps().collect();
    assert_eq!(walked.len(), 2);
    for (at, (walked, (from, to))) in walked
        .iter()
        .zip([(wrapped, middle), (middle, out)])
        .enumerate()
    {
        assert_eq!(walked.kind, StepKind::Venue { slot: 0 }, "{at}");
        assert_eq!(key(walked.metas[0] & 0x3f), VAULTS_PROGRAM, "{at}");
        assert_eq!((key(walked.src_ix), key(walked.dst_ix)), (from, to), "{at}");
        let patches: Vec<_> = walked
            .patches()
            .map(|p| (p.source, p.off, p.expect))
            .collect();
        let leg_req = LegReq {
            trader: TRADER,
            recipient: TRADER,
            payer: TRADER,
            input: steps[at].input,
            output: steps[at].output,
            amount_in: steps[at].amount_in,
            amount_out: steps[at].amount_out,
            slippage_bps: 50,
            mode: Mode::ExactIn,
            walk_steps: None,
            walk: Walk::WIDEST,
        };
        assert_eq!(
            patches,
            [
                (PatchSource::RunningIn, 1, steps[at].amount_in),
                (PatchSource::HopMinOut, 9, leg_req.min_out()),
            ],
            "{at}"
        );
        assert_eq!(
            dad_wire::amt32::rate(steps[at].amount_out, steps[at].amount_in),
            Some((walked.rate_num_raw, walked.rate_den_raw)),
            "{at}"
        );
    }

    // The claims: the two ends boundaries and gated, the payer and the
    // middle neither.
    let a = steps[0].amount_in as i64;
    let floor = dad_venue::min_out(steps[1].amount_out, 50) as i64;
    let boxes: Vec<_> = claims_of(swap).iter().map(|c| (c.0, c.1, c.2)).collect();
    assert_eq!(
        boxes,
        [
            (wrapped, -a, -a),
            (out, floor, i64::MAX),
            (TRADER, 0, i64::MAX),
            (middle, 0, i64::MAX),
        ]
    );
    let kinds: Vec<_> = view
        .claims()
        .map(|c| {
            (
                c.is_boundary(),
                c.has_ata_gate(),
                c.is_recipient(),
                c.is_fresh(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            (true, true, false, false),
            (true, true, false, false),
            (false, false, false, false),
            (false, false, false, false),
        ]
    );

    // Around it: creations, the wrap, the swap, the close; no tip.
    let ixs = &built.instructions;
    assert!(creates(&ixs[0], &wrapped) && creates(&ixs[1], &middle) && creates(&ixs[2], &out));
    assert_eq!(
        ixs[3],
        dad_tx::ix::transfer(&TRADER, &wrapped, steps[0].amount_in)
    );
    assert_eq!(ixs[4], dad_tx::ix::sync_native(&TOKEN_PROGRAM, &wrapped));
    assert_eq!(usize::from(built.swaps[0]), 5);
    assert!(closes(&ixs[6], &wrapped));
    assert_eq!(ixs.len(), 7, "{ixs:#?}");
    assert_eq!(built.tip_lamports, 0);
    // A version 1 transaction, with no lookup table, is written where a
    // blockhash is given.
    assert!(built.transaction.is_none());
    let with = Request {
        blockhash: Some([7; 32]),
        ..req
    };
    let written = run(&plan, &with).unwrap();
    let bytes = written.transaction.unwrap();
    assert_eq!(bytes[0], 0x81);
    assert!(bytes.len() <= 4_096);
    assert_eq!(written.instructions, built.instructions);
}

/// The claims of a route, exactly: a box wider than the route's own
/// amounts lets the program pass a swap that pays less or takes more.
fn exact_claims(built: &Built, steps: &[Step], allowance: i64) -> Vec<(Address, i64, i64)> {
    let a = steps[0].amount_in as i64;
    let floor = dad_venue::min_out(steps[steps.len() - 1].amount_out, 50).max(1) as i64;
    let mut want = vec![
        (ata(&TRADER, &WRAPPED_SOL_MINT), -a, -a),
        (ata(&TRADER, &Y), floor, i64::MAX),
        (TRADER, -allowance, i64::MAX),
    ];
    if steps.len() > 1 {
        want.push((ata(&TRADER, &X), 0, i64::MAX));
    }
    let got: Vec<_> = claims_of(swap_of(built))
        .into_iter()
        .map(|(account, lo, hi, _)| (account, lo, hi))
        .collect();
    assert_eq!(got, want);
    got
}

/// **No tip unless one is asked**, and a tip asked moves no claim: it is
/// the last instruction, a transfer from the payer, outside the swap.
#[test]
fn no_tip_is_sent_unless_asked() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    let req = request(&deploy, &facts, Mode::ExactIn);
    let without = run(&plan, &req).unwrap();
    let to_others = |built: &Built| {
        built
            .instructions
            .iter()
            .filter(|ix| ix.program_id == SYSTEM_PROGRAM)
            .filter(|ix| ix.accounts[1].pubkey != ata(&TRADER, &WRAPPED_SOL_MINT))
            .count()
    };
    assert_eq!(to_others(&without), 0);
    exact_claims(&without, &steps, 0);
    let tip = Tip {
        to: address("tip"),
        lamports: 10_000,
    };
    let with = run(
        &plan,
        &Request {
            tip: Some(tip),
            ..req
        },
    )
    .unwrap();
    assert_eq!(to_others(&with), 1);
    // The tip goes before the guarded swap, which holds the payer's
    // lamports to the end of the transaction.
    let sent = dad_tx::ix::transfer(&TRADER, &tip.to, 10_000);
    let at = with
        .instructions
        .iter()
        .position(|ix| *ix == sent)
        .expect("the tip");
    assert!(at < usize::from(with.swaps[0]), "the tip at {at}");
    assert_eq!(with.tip_lamports, 10_000);
    assert_eq!(swap_of(&with), swap_of(&without));
    exact_claims(&with, &steps, 0);
    // One step: the same three claims, none in the middle.
    let one = [steps[0]];
    let alone = planned(&[&*m.sol_x], &m.chain, &one);
    let built = run(&alone, &req).unwrap();
    let claims = claims_of(swap_of(&built));
    assert_eq!(claims.len(), 3);
    assert_eq!(
        claims[1].1,
        dad_venue::min_out(steps[0].amount_out, 50) as i64
    );
}

/// **A pool that will not pin its output on a leg**, though its venue says
/// it pins: its module declines the exact-out leg.
struct WillNotPin(Arc<dyn Pool>);

impl Pool for WillNotPin {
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
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("not on this pool today"));
        }
        self.0.leg(req, accounts, clock)
    }
}

/// **A pinned head that does not build is its own decline.**
/// An exact-out route of two steps whose first venue pins, with room for
/// the margin: the first leg is the venue's pinned instruction, asked for
/// what the second step needs and the margin `dad_tx::exact_out::pin`
/// gives, and the wallet does not spend its cap. Where that leg does not
/// build, the route is declined with the leg's word, `exact_out_shape`:
/// it is not built again as the chain fed with the cap, which spends more
/// than the route was served at.
#[test]
fn a_pinned_head_that_does_not_build_is_declined_with_its_label() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let steps = two_steps_out(&m, 1_000_000_000);
    let req = request(&deploy, &facts, Mode::ExactOut);

    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    let built = run(&plan, &req).unwrap();
    assert_eq!(built.shape, BuildShape::ExactOut);
    assert!(!built.spends_threshold);
    let deposit = steps[0].amount_in;
    let cap = max_in(deposit, 50);
    assert_eq!(
        (built.min_return, built.max_amount_in),
        (steps[1].amount_out, cap)
    );
    let pinned = pin(steps[1].amount_in, 50, deposit, cap).unwrap();
    assert!(pinned > steps[1].amount_in);
    let view = parse(&swap_of(&built).data, swap_of(&built).accounts.len()).unwrap();
    assert_eq!(view.amount_in(), cap);
    let head = view.steps().next().unwrap();
    // The pinned leg goes as its venue wrote it: no patch, its output the
    // pin, its ceiling its own quoted input raised by the slippage.
    assert_eq!(head.n_patches, 0);
    assert_eq!(head.data[0], 1);
    assert_eq!(head.data[1..9], pinned.to_le_bytes());
    assert_eq!(head.data[9..17], cap.to_le_bytes());
    // The source may lose at most the cap; the destination gets at least
    // what was asked.
    let claims = claims_of(swap_of(&built));
    assert_eq!((claims[0].1, claims[0].2), (-(cap as i64), 0));
    assert_eq!(claims[1].1, steps[1].amount_out as i64);

    let stubborn: Arc<dyn Pool> = Arc::new(WillNotPin(m.sol_x.clone()));
    let plan = planned(&[&*stubborn, &*m.x_y], &m.chain, &steps);
    assert_eq!(
        run(&plan, &req).map(|built| built.shape),
        Err(Declined::Leg {
            route: 0,
            step: 0,
            why: Decline::ExactOutShape("not on this pool today"),
        })
    );

    // With no margin to buy the route is the chain, fed with the cap,
    // which it spends: said, not hidden.
    let tight = Request {
        slippage_bps: 1,
        ..req
    };
    let built = run(&plan, &tight).unwrap();
    assert_eq!(built.shape, BuildShape::TokenExactIn);
    assert!(built.spends_threshold);
    let view = parse(&swap_of(&built).data, swap_of(&built).accounts.len()).unwrap();
    assert_eq!(view.amount_in(), max_in(deposit, 1));
}

/// **No row: declined in a route, sent alone as one step.** A deploy
/// whose config has no row for the kit's venue does not invoke it: a
/// route of two steps through it is declined `venue_not_allowed`, and a
/// single step on it is the venue's own instruction with no `swap`
/// program, with no fee.
#[test]
fn a_venue_with_no_row_is_sent_alone_or_not_at_all() {
    let m = market();
    let none = deploy(&[]);
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let req = request(&none, &facts, Mode::ExactIn);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    assert_eq!(
        run(&plan, &req).map(|b| b.form),
        Err(Declined::VenueNotAllowed(VAULTS_ID))
    );
    let one = [steps[0]];
    let alone = planned(&[&*m.sol_x], &m.chain, &one);
    let built = run(&alone, &req).unwrap();
    assert_eq!(built.form, Form::Direct);
    assert!(built
        .instructions
        .iter()
        .all(|ix| ix.program_id != none.program));
    let venue = &built.instructions[usize::from(built.swaps[0])];
    assert_eq!(venue.program_id, VAULTS_PROGRAM);
    let leg_req = dad_testkit::exact_in(
        &*m.sol_x,
        &m.chain,
        &CLOCK,
        WRAPPED_SOL_MINT,
        steps[0].amount_in,
        TRADER,
    )
    .unwrap();
    let leg = m
        .sol_x
        .leg(
            &LegReq {
                slippage_bps: 50,
                ..leg_req
            },
            &m.chain,
            &CLOCK,
        )
        .unwrap();
    assert_eq!(*venue, leg.swap);
    assert_eq!(
        built.min_return,
        dad_venue::min_out(steps[0].amount_out, 50)
    );
    let fee = Fee {
        wallet: FEES,
        bps: 20,
        on_input: true,
        priced: None,
    };
    assert_eq!(
        run(
            &alone,
            &Request {
                fee: Some(fee),
                ..req
            }
        )
        .map(|b| b.form),
        Err(Declined::PlatformFee(
            "a step sent alone has no program to take a fee"
        ))
    );
    // With the row, the same step goes through the program.
    let row = deploy(&[&KIT_VAULTS]);
    let routed = run(&alone, &request(&row, &facts, Mode::ExactIn)).unwrap();
    assert_eq!(routed.form, Form::Route);
}

/// A pool whose instruction holds no minimum and syncs the wrapped SOL it
/// pays; `false`, one whose leg says no place for its input.
struct Guarded(Arc<dyn Pool>, bool);
impl Pool for Guarded {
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
    fn requires_swap_program(&self, _input: &Address, _mode: Mode) -> bool {
        true
    }
    fn syncs_output(&self, output: &Address) -> bool {
        *output == WRAPPED_SOL_MINT
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let mut leg = self.0.leg(req, accounts, clock)?;
        if !self.1 {
            leg.amount_in_at = None;
        }
        Ok(leg)
    }
}

/// A venue without its own minimum can never use either direct fallback.
/// The second fallback is reachable even with a row, when a leg cannot be
/// fed input by the program. A regular leg still builds with a row.
#[test]
fn a_pool_that_needs_the_swap_program_cannot_fall_back_to_direct() {
    let m = market();
    let none = deploy(&[]);
    let row = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let patchable = Guarded(m.sol_x.clone(), true);
    let alone = planned(&[&patchable], &m.chain, &steps[..1]);
    let two = planned(&[&patchable, &*m.x_y], &m.chain, &steps);
    let req = request(&none, &facts, Mode::ExactIn);
    assert_eq!(
        run(&alone, &req).map(|b| b.form),
        Err(Declined::VenueNotAllowed(VAULTS_ID))
    );
    assert_eq!(
        run(&two, &req).map(|b| b.form),
        Err(Declined::VenueNotAllowed(VAULTS_ID))
    );
    let req = request(&row, &facts, Mode::ExactIn);
    assert_eq!(run(&alone, &req).map(|b| b.form), Ok(Form::Route));
    let not_patchable = Guarded(m.sol_x.clone(), false);
    let alone = planned(&[&not_patchable], &m.chain, &steps[..1]);
    assert_eq!(
        run(&alone, &req).map(|b| b.form),
        Err(Declined::Unbuildable(
            "the venue's own instruction cannot enforce the minimum output",
        ))
    );
}

/// **A wrapped SOL account a pool syncs as it pays it is synced before the
/// swap**, once, after its creation where it has one, unless the request
/// read it absent: the transaction then makes it.
#[test]
fn an_account_a_pool_syncs_is_synced_before_the_swap() {
    let m = market();
    let syncs = Guarded(m.sol_x.clone(), true);
    let row = deploy(&[&KIT_VAULTS]);
    let sale = [step(&syncs, &m.chain, X, 1_000_000_000, Mode::ExactIn)];
    let paid = ata(&TRADER, &WRAPPED_SOL_MINT);
    let sync = dad_tx::ix::sync_native(&TOKEN_PROGRAM, &paid);
    for (pool, fact, synced) in [
        (&syncs as &dyn Pool, Fact::NotKnown, true),
        (&syncs, Fact::Exists, true),
        (&syncs, Fact::Lamports(1_000), true),
        (&syncs, Fact::Absent, false),
        (&*m.sol_x, Fact::Exists, false),
    ] {
        let facts = Facts(vec![(paid, fact)]);
        let plan = planned(&[pool], &m.chain, &sale);
        let built = run(&plan, &request(&row, &facts, Mode::ExactIn)).unwrap();
        let ixs = &built.instructions;
        let at: Vec<usize> = (0..ixs.len()).filter(|at| ixs[*at] == sync).collect();
        assert_eq!(at.len(), usize::from(synced), "{fact:?}");
        let made = ixs.iter().position(|ix| creates(ix, &paid));
        assert!(at.iter().all(|at| made < Some(*at)), "{fact:?}");
        assert!(
            at.iter().all(|at| *at < usize::from(built.swaps[0])),
            "{fact:?}"
        );
    }
}

/// **A row at another number is no row of the venue.** The config's row
/// of the kit vaults' program, written at the number 200, would make the
/// program tag the step with 200: the route of two steps through it is
/// declined `venue_not_allowed`, and the single step is the venue's own
/// instruction, as with no row; at its own number it is a route (red: a
/// row found by its program alone).
#[test]
fn a_row_at_another_number_is_no_row_of_the_venue() {
    let m = market();
    let mut other = deploy(&[&KIT_VAULTS]);
    let numbered = Info {
        id: dad_venue::VenueId(200),
        ..*KIT_VAULTS.info()
    };
    let row = KIT_VAULTS.row().of(&numbered).unwrap();
    assert!(ConfigMut::new(&mut other.config_data)
        .unwrap()
        .set_row(0, &row.encode()));
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let req = request(&other, &facts, Mode::ExactIn);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    assert_eq!(
        run(&plan, &req).map(|b| b.form),
        Err(Declined::VenueNotAllowed(VAULTS_ID))
    );
    let one = [steps[0]];
    let alone = planned(&[&*m.sol_x], &m.chain, &one);
    assert_eq!(run(&alone, &req).map(|b| b.form), Ok(Form::Direct));
    let own = deploy(&[&KIT_VAULTS]);
    let routed = run(&alone, &request(&own, &facts, Mode::ExactIn)).unwrap();
    assert_eq!(routed.form, Form::Route);
}

/// **An account in the middle is closed only where this request read it
/// absent.** Not known: created, never closed, and its claim says nothing
/// of what it held. Said to exist: neither created nor closed. Read
/// absent: created, its claim `FRESH`, and closed after the route.
#[test]
fn a_middle_account_is_closed_only_on_an_absence_read_in_this_request() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let steps = two_steps(&m, 2_000_000_000);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    let middle = ata(&TRADER, &X);
    for (fact, created, closed, fresh) in [
        (Fact::NotKnown, true, false, false),
        (Fact::Exists, false, false, false),
        (Fact::Lamports(1_000), true, false, false),
        (Fact::Absent, true, true, true),
    ] {
        let facts = Facts(vec![(middle, fact)]);
        let built = run(&plan, &request(&deploy, &facts, Mode::ExactIn)).unwrap();
        let ixs = &built.instructions;
        assert_eq!(
            ixs.iter().any(|ix| creates(ix, &middle)),
            created,
            "{fact:?}"
        );
        assert_eq!(ixs.iter().any(|ix| closes(ix, &middle)), closed, "{fact:?}");
        let claim = claims_of(swap_of(&built))
            .into_iter()
            .find(|claim| claim.0 == middle)
            .unwrap();
        assert_eq!(claim.3 & 1 != 0, fresh, "{fact:?}");
        if closed {
            let close = ixs.iter().find(|ix| closes(ix, &middle)).unwrap();
            assert_eq!(
                *close,
                dad_tx::ix::close_account(&TOKEN_PROGRAM, &middle, &TRADER, &TRADER)
            );
            assert!(usize::from(built.swaps[0]) < ixs.iter().position(|ix| ix == close).unwrap());
        }
    }
}

/// **A pool whose legs may leave some of their input** in the account they
/// pay from.
struct Leaves(Arc<dyn Pool>, Kept);

impl Pool for Leaves {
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
    fn keeps_input(&self, _q: &Query<'_>) -> Kept {
        self.1
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.0.leg(req, accounts, clock)
    }
}

/// **What a leg may leave in the middle decides the route.** Dust in
/// wrapped SOL: built whatever is known of the account, and closed where
/// the transaction made it. Dust in another mint: built, and left open,
/// only where the wallet has the account. More than dust: built and left
/// open. Whichever it is, the source of a first leg may keep it.
#[test]
fn dust_in_the_middle_closes_in_wrapped_sol_and_else_needs_the_wallets_account() {
    let mut chain = Chain::new();
    let x_sol = vaults(&mut chain, "pool x/sol", X, WRAPPED_SOL_MINT);
    let y_sol = vaults(&mut chain, "pool y/sol", Y, WRAPPED_SOL_MINT);
    let y_x = vaults(&mut chain, "pool y/x", Y, X);
    let deploy = deploy(&[&KIT_VAULTS]);
    // Built, and whether the middle closes; or not built.
    let no_route = None;
    for (first, second, input, middle, kept, fact, want) in [
        (
            &x_sol,
            &y_sol,
            X,
            WRAPPED_SOL_MINT,
            Kept::Dust,
            Fact::Absent,
            Some(true),
        ),
        (
            &x_sol,
            &y_sol,
            X,
            WRAPPED_SOL_MINT,
            Kept::Dust,
            Fact::Exists,
            Some(false),
        ),
        (
            &x_sol,
            &y_sol,
            X,
            WRAPPED_SOL_MINT,
            Kept::Dust,
            Fact::NotKnown,
            Some(false),
        ),
        (
            &x_sol,
            &y_sol,
            X,
            WRAPPED_SOL_MINT,
            Kept::Lots,
            Fact::Absent,
            Some(false),
        ),
        (
            &x_sol,
            &y_x,
            WRAPPED_SOL_MINT,
            X,
            Kept::Nothing,
            Fact::Absent,
            Some(true),
        ),
        (
            &x_sol,
            &y_x,
            WRAPPED_SOL_MINT,
            X,
            Kept::Dust,
            Fact::Absent,
            no_route,
        ),
        (
            &x_sol,
            &y_x,
            WRAPPED_SOL_MINT,
            X,
            Kept::Dust,
            Fact::Lamports(1_000),
            no_route,
        ),
        (
            &x_sol,
            &y_x,
            WRAPPED_SOL_MINT,
            X,
            Kept::Dust,
            Fact::NotKnown,
            no_route,
        ),
        (
            &x_sol,
            &y_x,
            WRAPPED_SOL_MINT,
            X,
            Kept::Dust,
            Fact::Exists,
            Some(false),
        ),
        (
            &x_sol,
            &y_x,
            WRAPPED_SOL_MINT,
            X,
            Kept::Lots,
            Fact::Absent,
            Some(false),
        ),
    ] {
        let what = format!("{kept:?} of {middle}, {fact:?}");
        let leaves = Leaves(second.clone(), kept);
        let steps = [
            hand(&**first, input, 1_000_000_000, 3_000_000_000),
            hand(&leaves, middle, 3_000_000_000, 900_000_000),
        ];
        let plan = planned(&[&**first, &leaves], &chain, &steps);
        let account = ata(&TRADER, &middle);
        let facts = Facts(vec![(account, fact)]);
        let built = run(&plan, &request(&deploy, &facts, Mode::ExactIn));
        let Some(closed) = want else {
            assert_eq!(built.unwrap_err().label(), "unbuildable", "{what}");
            continue;
        };
        assert_eq!(closes_of(&built.unwrap(), &account) == 1, closed, "{what}");
    }
    // The leg in front: its source keeps what it leaves, and nothing in
    // the middle stops it.
    for (kept, highest) in [
        (Kept::Nothing, -1_000_000_000),
        (Kept::Dust, 0),
        (Kept::Lots, 0),
    ] {
        let leaves = Leaves(x_sol.clone(), kept);
        let steps = [
            hand(&leaves, WRAPPED_SOL_MINT, 1_000_000_000, 3_000_000_000),
            hand(&*y_x, X, 3_000_000_000, 900_000_000),
        ];
        let plan = planned(&[&leaves, &*y_x], &chain, &steps);
        let built = run(&plan, &request(&deploy, &Facts(vec![]), Mode::ExactIn)).unwrap();
        let source = ata(&TRADER, &WRAPPED_SOL_MINT);
        let claim = claims_of(swap_of(&built))
            .into_iter()
            .find(|claim| claim.0 == source)
            .unwrap();
        assert_eq!((claim.1, claim.2), (-1_000_000_000, highest), "{kept:?}");
    }
}

/// **A pool whose venue's program pays only the wallet that signs.**
struct SignerOnly(Arc<dyn Pool>, &'static Info);

impl SignerOnly {
    fn of(pool: Arc<dyn Pool>) -> SignerOnly {
        let info = Info {
            signer_bound_output: SignerBound::BOTH,
            ..*pool.info()
        };
        SignerOnly(pool, Box::leak(Box::new(info)))
    }
}

impl Pool for SignerOnly {
    fn info(&self) -> &'static Info {
        self.1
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
        self.0.leg(req, accounts, clock)
    }
}

/// **Another recipient**: the last leg pays the recipient's own token
/// account, which the program holds to the recipient's wallet; a venue
/// that pays only the signer is declined with the leg's word before a leg
/// is built; and a fee on the output is not taken from another wallet.
#[test]
fn another_recipient_is_paid_by_the_last_leg() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    let req = Request {
        recipient: ANOTHER,
        ..request(&deploy, &facts, Mode::ExactIn)
    };
    let built = run(&plan, &req).unwrap();
    let swap = swap_of(&built);
    let view = parse(&swap.data, swap.accounts.len()).unwrap();
    let theirs = ata(&ANOTHER, &Y);
    let claim = view.claims().nth(1).unwrap();
    assert_eq!(swap.accounts[usize::from(claim.acct_ix)].pubkey, theirs);
    assert!(claim.is_recipient());
    assert!(built.instructions.iter().any(|ix| creates(ix, &theirs)));
    assert!(!built
        .instructions
        .iter()
        .any(|ix| creates(ix, &ata(&TRADER, &Y))));
    let fee = Fee {
        wallet: FEES,
        bps: 20,
        on_input: false,
        priced: None,
    };
    assert_eq!(
        run(
            &plan,
            &Request {
                fee: Some(fee),
                ..req
            }
        )
        .map(|b| b.form),
        Err(Declined::PlatformFee(
            "a fee on the output is not taken from another wallet's account"
        ))
    );
    let bound: Arc<dyn Pool> = Arc::new(SignerOnly::of(m.x_y.clone()));
    let plan = planned(&[&*m.sol_x, &*bound], &m.chain, &steps);
    assert_eq!(
        run(&plan, &req).map(|b| b.form),
        Err(Declined::Leg {
            route: 0,
            step: 1,
            why: Decline::Recipient(
                "the last venue pays only the wallet that signs, or pays native SOL"
            ),
        })
    );
    // For the trader itself it builds.
    assert!(run(
        &plan,
        &Request {
            recipient: TRADER,
            ..req
        }
    )
    .is_ok());
}

/// **The integrator's fee**, on the input: the header carries it, paid
/// into the fee wallet's token account of the input mint, which the
/// prelude creates, and the floor of a fee the quote did not price makes
/// room for it. The deploy's ceiling and its pin are held by tests of
/// their own.
#[test]
fn the_fee_is_the_programs_to_take() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    let fee = Fee {
        wallet: FEES,
        bps: 20,
        on_input: true,
        priced: None,
    };
    let req = Request {
        fee: Some(fee),
        ..request(&deploy, &facts, Mode::ExactIn)
    };
    let built = run(&plan, &req).unwrap();
    let swap = swap_of(&built);
    let view = parse(&swap.data, swap.accounts.len()).unwrap();
    assert!(view.fee_present() && view.fee_on_input());
    assert_eq!(view.fee_bps(), 20);
    let account = ata(&FEES, &WRAPPED_SOL_MINT);
    assert_eq!(
        swap.accounts[usize::from(view.fee_acct_ix())].pubkey,
        account
    );
    assert!(built.instructions.iter().any(|ix| creates(ix, &account)));
    // Unpriced: the floor makes room for it.
    assert_eq!(
        built.min_return,
        dad_venue::min_out(steps[1].amount_out * 9_980 / 10_000, 50)
    );
}

// ---------------------------------------------------------------------
// One test a rule: each of the build's guards on what moves, and on what
// a route goes through.
// ---------------------------------------------------------------------

/// A step with amounts of its own, priced on nothing: what the build is
/// handed where the rule under test is not the price.
fn hand(pool: &dyn Pool, input: Address, amount_in: u64, amount_out: u64) -> Step {
    Step {
        pool: pool.key(),
        input,
        output: pool.pair().other(&input).unwrap().mint,
        amount_in,
        amount_out,
        walk: Walk::WIDEST,
        ..Step::default()
    }
}

/// A pool of the kit at `key`, of `base` against `quote`, put on `chain`.
fn vaults(chain: &mut Chain, key: &str, base: Address, quote: Address) -> Arc<dyn Pool> {
    let spec = VaultsSpec::new(
        address(key),
        base,
        quote,
        [4_000_000_000_000, 1_000_000_000_000],
    );
    spec.put(chain);
    KIT_VAULTS.open(&spec.candidate(), &*chain).unwrap()
}

/// A pool of the kit whose base is a mint of Token-2022 written as
/// `mint`.
fn vaults_2022(
    chain: &mut Chain,
    key: &str,
    base: Address,
    quote: Address,
    mint: Vec<u8>,
) -> Arc<dyn Pool> {
    chain.put(
        base,
        dad_testkit::accounts::account(TOKEN_2022_PROGRAM, mint, 1_461_600),
    );
    let spec = VaultsSpec::new(
        address(key),
        base,
        quote,
        [4_000_000_000_000, 1_000_000_000_000],
    )
    .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
    spec.put(chain);
    KIT_VAULTS.open(&spec.candidate(), &*chain).unwrap()
}

/// A pool of the kit whose quote is a mint of Token-2022 already on
/// `chain`.
fn vaults_quote_2022(chain: &mut Chain, key: &str, base: Address, quote: Address) -> Arc<dyn Pool> {
    let spec = VaultsSpec::new(
        address(key),
        base,
        quote,
        [900_000_000_000, 3_000_000_000_000],
    )
    .programs(TOKEN_PROGRAM, TOKEN_2022_PROGRAM);
    spec.put(chain);
    KIT_VAULTS.open(&spec.candidate(), &*chain).unwrap()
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

fn closes_of(built: &Built, account: &Address) -> usize {
    built
        .instructions
        .iter()
        .filter(|ix| closes(ix, account))
        .count()
}

/// **The output's wrapped SOL is unwrapped only for the trader.** A sale
/// of X for wrapped SOL closes the trader's wrapped account to the
/// trader; for another recipient nothing is closed: only an account's
/// owner may close it, and the payer is not owed what the recipient
/// received.
#[test]
fn wrapped_sol_is_unwrapped_only_for_the_trader() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let one = [step(&*m.sol_x, &m.chain, X, 5_000_000_000, Mode::ExactIn)];
    let plan = planned(&[&*m.sol_x], &m.chain, &one);
    let req = request(&deploy, &facts, Mode::ExactIn);
    let mine = run(&plan, &req).unwrap();
    assert_eq!(closes_of(&mine, &ata(&TRADER, &WRAPPED_SOL_MINT)), 1);
    let theirs = run(
        &plan,
        &Request {
            recipient: ANOTHER,
            ..req
        },
    )
    .unwrap();
    assert!(!theirs
        .instructions
        .iter()
        .any(|ix| ix.program_id == TOKEN_PROGRAM && ix.data == [9]));
}

/// **A route from wrapped SOL back to it closes its one account once**:
/// the input's account is the output's, and a second close would revert
/// the transaction. Its claim is the cycle's one net box.
#[test]
fn a_route_back_to_wrapped_sol_closes_its_account_once() {
    let mut m = market();
    let back = vaults(&mut m.chain, "pool x/sol again", X, WRAPPED_SOL_MINT);
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let first = step(
        &*m.sol_x,
        &m.chain,
        WRAPPED_SOL_MINT,
        2_000_000_000,
        Mode::ExactIn,
    );
    let second = step(&*back, &m.chain, X, first.amount_out, Mode::ExactIn);
    let steps = [first, second];
    let plan = planned(&[&*m.sol_x, &*back], &m.chain, &steps);
    let built = run(&plan, &request(&deploy, &facts, Mode::ExactIn)).unwrap();
    let wrapped = ata(&TRADER, &WRAPPED_SOL_MINT);
    assert_eq!(closes_of(&built, &wrapped), 1);
    let claims = claims_of(swap_of(&built));
    let a = steps[0].amount_in as i64;
    let floor = dad_venue::min_out(steps[1].amount_out, 50) as i64;
    assert_eq!(
        (claims[0].0, claims[0].1, claims[0].2),
        (wrapped, floor - a, i64::MAX)
    );
}

/// **An account in the middle is closed only on a mint that cannot keep
/// a fee in it.** Read absent and made by the transaction: closed on a
/// mint of the token program, also where the mint's bytes are not held,
/// and on a mint of Token-2022 with no transfer fee; kept open on one that
/// withholds a fee, on one whose fee is nothing on both schedules, and on
/// one whose bytes are not held.
#[test]
fn a_middle_is_closed_only_on_a_mint_that_keeps_no_fee() {
    use dad_testkit::accounts::Mint;
    let middle_2022 = pda::ata(&TRADER, &TOKEN_2022_PROGRAM, &X).unwrap();
    for (what, mint, hide, closed) in [
        (
            "withholding",
            Some(Mint::spl(6).with_fee(100, u64::MAX)),
            false,
            false,
        ),
        (
            "a fee of nothing",
            Some(Mint::spl(6).with_fee(0, 0)),
            false,
            false,
        ),
        (
            "no fee",
            Some(Mint::token_2022(6).pausable(false)),
            false,
            true,
        ),
        (
            "not held",
            Some(Mint::token_2022(6).pausable(false)),
            true,
            false,
        ),
        ("the token program's, not held", None, true, true),
    ] {
        let mut chain = Chain::new();
        let sol_x = match mint {
            Some(mint) => vaults_2022(&mut chain, "pool x/sol", X, WRAPPED_SOL_MINT, mint.bytes()),
            None => vaults(&mut chain, "pool x/sol", X, WRAPPED_SOL_MINT),
        };
        let x_y = if mint.is_some() {
            vaults_quote_2022(&mut chain, "pool y/x", Y, X)
        } else {
            vaults(&mut chain, "pool y/x", Y, X)
        };
        let account = if mint.is_some() {
            middle_2022
        } else {
            ata(&TRADER, &X)
        };
        let steps = [
            hand(&*sol_x, WRAPPED_SOL_MINT, 1_000_000_000, 3_000_000_000),
            hand(&*x_y, X, 3_000_000_000, 900_000_000),
        ];
        let hidden = Hiding(&chain, X);
        let accounts: &dyn Accounts = if hide { &hidden } else { &chain };
        let plan = planned(&[&*sol_x, &*x_y], accounts, &steps);
        let deploy = deploy(&[&KIT_VAULTS]);
        let facts = Facts(vec![(account, Fact::Absent)]);
        let built = run(&plan, &request(&deploy, &facts, Mode::ExactIn)).unwrap();
        assert!(
            built.instructions.iter().any(|ix| creates(ix, &account)),
            "{what}"
        );
        let close = built
            .instructions
            .iter()
            .any(|ix| ix.data == [9] && ix.accounts[0].pubkey == account);
        assert_eq!(close, closed, "{what}");
    }
}

/// **The fee is not paid into the account it is taken from**: a fee on
/// the input to the trader's own wallet would be paid into the account it
/// leaves.
#[test]
fn a_fee_is_not_paid_into_the_account_it_is_taken_from() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    let fee = Fee {
        wallet: TRADER,
        bps: 20,
        on_input: true,
        priced: None,
    };
    let req = Request {
        fee: Some(fee),
        ..request(&deploy, &facts, Mode::ExactIn)
    };
    assert_eq!(
        run(&plan, &req).map(|b| b.form),
        Err(Declined::PlatformFee(
            "the fee is paid into the account it is taken from"
        ))
    );
    assert!(run(
        &plan,
        &Request {
            fee: Some(Fee {
                wallet: FEES,
                ..fee
            }),
            ..req
        }
    )
    .is_ok());
}

/// **A fee in SOL that would leave its wallet under rent is declined.** On
/// a curve bought with the trader's own SOL the fee on the input is paid
/// to the fee wallet itself. Where the request read that wallet absent
/// and the fee is under what keeps an account of no data alive, the
/// runtime would refuse the whole transaction after the swap ran: it is
/// declined here. A wallet that exists, or a fee over that, is paid.
#[test]
fn a_fee_in_sol_that_would_leave_its_wallet_under_rent_is_declined() {
    use dad_testkit::curve::CurveSpec;
    use dad_testkit::KIT_CURVE;
    let mut chain = Chain::new();
    let spec = CurveSpec::new(address("curve coin"));
    spec.put(&mut chain);
    let curve = KIT_CURVE.open(&spec.candidate(), &chain).unwrap();
    let deploy = deploy(&[&KIT_CURVE]);
    let fee = Fee {
        wallet: FEES,
        bps: 20,
        on_input: true,
        priced: None,
    };
    // 20 bps of 0.1 SOL is 200,000 lamports, under the 890,880 of an
    // account of no data at 6,960 a byte; of 1 SOL, 2,000,000, over it.
    for (sol, fact, built) in [
        (100_000_000, Fact::Absent, false),
        (100_000_000, Fact::Exists, true),
        (100_000_000, Fact::NotKnown, true),
        (1_000_000_000, Fact::Absent, true),
    ] {
        let one = [step(&*curve, &chain, WRAPPED_SOL_MINT, sol, Mode::ExactIn)];
        let plan = planned(&[&*curve], &chain, &one);
        let facts = Facts(vec![(FEES, fact)]);
        let req = Request {
            fee: Some(fee),
            ..request(&deploy, &facts, Mode::ExactIn)
        };
        let answer = run(&plan, &req);
        assert_eq!(
            answer.is_ok(),
            built,
            "{sol} {fact:?}: {:?}",
            answer.as_ref().err()
        );
        if let Ok(built) = answer {
            let swap = swap_of(&built);
            let view = parse(&swap.data, swap.accounts.len()).unwrap();
            assert_eq!(swap.accounts[usize::from(view.fee_acct_ix())].pubkey, FEES);
        } else {
            assert_eq!(
                answer.map(|b| b.form),
                Err(Declined::PlatformFee(
                    "the fee in SOL would open the fee wallet under the rent an account needs"
                ))
            );
        }
    }
}

/// **A deploy that pins the fee takes it only for its fee authority.**
#[test]
fn a_pinned_fee_goes_only_to_the_deploys_fee_authority() {
    let m = market();
    let pinned = deploy_with(
        &[&KIT_VAULTS],
        &Params {
            flags: dad_wire::consts::CFG_FEE_PINNED,
            ..params()
        },
    );
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    let fee = Fee {
        wallet: FEES,
        bps: 20,
        on_input: true,
        priced: None,
    };
    let req = Request {
        fee: Some(fee),
        ..request(&pinned, &facts, Mode::ExactIn)
    };
    assert_eq!(
        run(&plan, &req).map(|b| b.form),
        Err(Declined::PlatformFee(
            "the deploy's config takes the fee only for its own fee authority"
        ))
    );
    let authority = Fee {
        wallet: address("admin"),
        ..fee
    };
    assert!(run(
        &plan,
        &Request {
            fee: Some(authority),
            ..req
        }
    )
    .is_ok());
}

/// **A fee past the deploy's own ceiling is declined**, at its ceiling it
/// is taken.
#[test]
fn a_fee_past_the_deploys_ceiling_is_declined() {
    let m = market();
    let low = deploy_with(
        &[&KIT_VAULTS],
        &Params {
            max_fee_bps: 10,
            ..params()
        },
    );
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    let fee = |bps| Fee {
        wallet: FEES,
        bps,
        on_input: true,
        priced: None,
    };
    let req = request(&low, &facts, Mode::ExactIn);
    assert_eq!(
        run(
            &plan,
            &Request {
                fee: Some(fee(11)),
                ..req
            }
        )
        .map(|b| b.form),
        Err(Declined::PlatformFee(
            "the deploy's config takes no fee this high"
        ))
    );
    assert!(run(
        &plan,
        &Request {
            fee: Some(fee(10)),
            ..req
        }
    )
    .is_ok());
}

/// A mint of Token-2022 with one extension written as `kind` and `value`.
fn mint_2022_with(kind: u16, value: &[u8]) -> Vec<u8> {
    let mut d = dad_testkit::accounts::Mint::spl(6).bytes();
    d.resize(165, 0);
    d.push(1);
    d.extend_from_slice(&kind.to_le_bytes());
    d.extend_from_slice(&(value.len() as u16).to_le_bytes());
    d.extend_from_slice(value);
    d
}

/// **A mint at an end of the route that the deploy's mask denies is
/// declined**: a Token-2022 output whose new accounts start frozen. The
/// same mint whose new accounts start open goes.
#[test]
fn a_boundary_mint_the_config_denies_is_declined() {
    for (state, declined) in [(2u8, true), (1, false)] {
        let mut chain = Chain::new();
        let sol_x = vaults(&mut chain, "pool x/sol", X, WRAPPED_SOL_MINT);
        // Default account state, the extension of type 6.
        let x_y = vaults_2022(&mut chain, "pool y/x", Y, X, mint_2022_with(6, &[state]));
        let steps = [
            hand(&*sol_x, WRAPPED_SOL_MINT, 1_000_000_000, 3_000_000_000),
            hand(&*x_y, X, 3_000_000_000, 900_000_000),
        ];
        let plan = planned(&[&*sol_x, &*x_y], &chain, &steps);
        let deploy = deploy(&[&KIT_VAULTS]);
        let facts = Facts(Vec::new());
        let answer = run(&plan, &request(&deploy, &facts, Mode::ExactIn)).map(|b| b.form);
        if declined {
            assert_eq!(answer, Err(Declined::Wire("MintExtensionDenied")));
        } else {
            assert_eq!(answer, Ok(Form::Route));
        }
    }
}

/// **A mint whose transfers are stopped stops the route**: a Token-2022
/// mint in the middle, paused by its issuer. Not paused, it goes.
#[test]
fn a_mint_whose_transfers_are_stopped_stops_the_route() {
    use dad_testkit::accounts::Mint;
    for (paused, declined) in [(true, true), (false, false)] {
        let mut chain = Chain::new();
        let sol_x = vaults_2022(
            &mut chain,
            "pool x/sol",
            X,
            WRAPPED_SOL_MINT,
            Mint::spl(6).pausable(paused).bytes(),
        );
        let x_y = vaults_quote_2022(&mut chain, "pool y/x", Y, X);
        let steps = [
            hand(&*sol_x, WRAPPED_SOL_MINT, 1_000_000_000, 3_000_000_000),
            hand(&*x_y, X, 3_000_000_000, 900_000_000),
        ];
        let plan = planned(&[&*sol_x, &*x_y], &chain, &steps);
        let deploy = deploy(&[&KIT_VAULTS]);
        let facts = Facts(Vec::new());
        let answer = run(&plan, &request(&deploy, &facts, Mode::ExactIn)).map(|b| b.form);
        if declined {
            assert_eq!(answer, Err(Declined::TransferGuard(X)));
        } else {
            assert_eq!(answer, Ok(Form::Route));
        }
    }
}

/// **An exact-out route that crosses a mint twice keeps the chain**, fed
/// with the cap, which it spends: SOL to X to SOL to Y has one net box on
/// the wrapped-SOL account the program would hold a pinned head to. The
/// same amounts on SOL to X to Y, which crosses each mint once, pin the
/// first step.
#[test]
fn an_exact_out_route_crossing_a_mint_twice_keeps_the_chain() {
    let mut m = market();
    let back = vaults(&mut m.chain, "pool x/sol again", X, WRAPPED_SOL_MINT);
    let y_sol = vaults(&mut m.chain, "pool y/sol", Y, WRAPPED_SOL_MINT);
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let req = request(&deploy, &facts, Mode::ExactOut);
    let twice = [
        hand(&*m.sol_x, WRAPPED_SOL_MINT, 1_000_000_000, 3_000_000_000),
        hand(&*back, X, 3_000_000_000, 990_000_000),
        hand(&*y_sol, WRAPPED_SOL_MINT, 990_000_000, 3_500_000_000),
    ];
    let plan = planned(&[&*m.sol_x, &*back, &*y_sol], &m.chain, &twice);
    let built = run(&plan, &req).unwrap();
    assert_eq!(built.shape, BuildShape::TokenExactIn);
    assert!(built.spends_threshold);
    let once = [
        hand(&*m.sol_x, WRAPPED_SOL_MINT, 1_000_000_000, 3_000_000_000),
        hand(&*m.x_y, X, 3_000_000_000, 900_000_000),
    ];
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &once);
    let built = run(&plan, &req).unwrap();
    assert_eq!(built.shape, BuildShape::ExactOut);
    assert!(!built.spends_threshold);
}

/// **Without the wrap the route spends the wallet's wrapped SOL**: no
/// transfer into the account, no sync, and no close of it before or
/// after; the swap instruction is the same.
#[test]
fn without_the_wrap_the_route_spends_the_wallets_wrapped_sol() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    let req = request(&deploy, &facts, Mode::ExactIn);
    let wrapped = run(&plan, &req).unwrap();
    let kept = run(
        &plan,
        &Request {
            wrap_sol: false,
            ..req
        },
    )
    .unwrap();
    let account = ata(&TRADER, &WRAPPED_SOL_MINT);
    assert!(!kept
        .instructions
        .iter()
        .any(|ix| ix.program_id == SYSTEM_PROGRAM));
    assert!(!kept.instructions.iter().any(|ix| ix.data == [17]));
    assert_eq!(closes_of(&kept, &account), 0);
    assert_eq!(closes_of(&wrapped, &account), 1);
    assert_eq!(swap_of(&kept), swap_of(&wrapped));
    assert_eq!(kept.instructions.len(), wrapped.instructions.len() - 3);
}

/// **A route through the program has one signer, who pays**: a trader
/// that is not the payer is declined before any leg is built.
#[test]
fn a_route_through_the_program_has_one_signer() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    let req = Request {
        payer: ANOTHER,
        ..request(&deploy, &facts, Mode::ExactIn)
    };
    assert_eq!(
        run(&plan, &req).map(|b| b.form),
        Err(Declined::Wire(
            "a route through the swap program has one signer, who pays"
        ))
    );
}

/// **A pool whose module lists its token accounts in another order**:
/// the destination first, as a buy on some venues does.
struct Reversed(Arc<dyn Pool>);

impl Pool for Reversed {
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
        leg.token_accounts.reverse();
        Ok(leg)
    }
}

/// **The creations go leg by leg, the account a leg takes from first**,
/// then the one it pays into, whatever order the module lists them in.
#[test]
fn the_creations_go_source_first_leg_by_leg() {
    let m = market();
    let deploy = deploy(&[&KIT_VAULTS]);
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let (one, two): (Arc<dyn Pool>, Arc<dyn Pool>) = (
        Arc::new(Reversed(m.sol_x.clone())),
        Arc::new(Reversed(m.x_y.clone())),
    );
    let plan = planned(&[&*one, &*two], &m.chain, &steps);
    let built = run(&plan, &request(&deploy, &facts, Mode::ExactIn)).unwrap();
    let made: Vec<Address> = built
        .instructions
        .iter()
        .filter(|ix| ix.program_id == ASSOCIATED_TOKEN_PROGRAM)
        .map(|ix| ix.accounts[1].pubkey)
        .collect();
    assert_eq!(
        made,
        [
            ata(&TRADER, &WRAPPED_SOL_MINT),
            ata(&TRADER, &X),
            ata(&TRADER, &Y)
        ]
    );
}

/// **The guard follows the deploy's config**: with no flag the `swap`
/// instruction asks for it and names the Instructions sysvar, last, and its
/// compute counts the guard's reading of each instruction after it; with
/// `IX_GUARD_OFF` it does neither, and is otherwise the same instruction.
#[test]
fn the_swap_asks_for_the_guard_unless_the_config_turns_it_off() {
    let m = market();
    let facts = Facts(Vec::new());
    let steps = two_steps(&m, 2_000_000_000);
    let plan = planned(&[&*m.sol_x, &*m.x_y], &m.chain, &steps);
    let on = deploy(&[&KIT_VAULTS]);
    let off = deploy_with(
        &[&KIT_VAULTS],
        &Params {
            flags: dad_wire::consts::CFG_IX_GUARD_OFF,
            ..params()
        },
    );
    let guarded = run(&plan, &request(&on, &facts, Mode::ExactIn)).unwrap();
    let open = run(&plan, &request(&off, &facts, Mode::ExactIn)).unwrap();
    let (with, without) = (swap_of(&guarded), swap_of(&open));
    let view = parse(&with.data, with.accounts.len()).unwrap();
    assert!(view.ix_guard());
    assert_eq!(
        with.accounts
            .last()
            .map(|meta| (meta.pubkey, meta.is_writable)),
        Some((INSTRUCTIONS_SYSVAR, false))
    );
    assert!(!parse(&without.data, without.accounts.len())
        .unwrap()
        .ix_guard());
    assert!(without
        .accounts
        .iter()
        .all(|m| m.pubkey != INSTRUCTIONS_SYSVAR));
    assert_eq!(
        with.accounts[..with.accounts.len() - 1],
        without.accounts[..]
    );
    // The guard's own and its reading of what follows: 150 and 100 an
    // instruction after the swap.
    let after = guarded.instructions.len() - usize::from(guarded.swaps[0]) - 1;
    assert!(after > 0, "the closes follow the swap");
    let units = |built: &Built| {
        let swap = swap_of(built);
        let at = usize::from(built.swaps[0]);
        dad_assembler::envelope_units(swap, built.instructions.len() - at - 1, &|_| None, &|_| {
            None
        })
    };
    assert!(units(&guarded) >= units(&open) + 150 + 100 * after as u32);
}
