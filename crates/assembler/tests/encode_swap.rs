//! **The `swap` instruction of legs the caller built**: [`encode_swap`]
//! writes, for a route whose legs and transaction a caller builds itself,
//! the instruction [`build`] writes for its own, byte for byte, and
//! declines what the build declines; [`SwapConfig`] reads the config as
//! the program reads it.

use std::borrow::Cow;
use std::sync::Arc;

use dad_assembler::{
    build, encode_swap, encode_swap_in, BuildScratch, Built, Declined, Deploy, End, Fact, Fee,
    Intermediate, Planned, PlannedStep, Priority, Request, Spend, SwapConfig, SwapFee, SwapLeg,
    SwapRoute, WalletFacts, MAX_STEPS, PAYER_RENT_CAP,
};
use dad_search::route::Step;
use dad_testkit::accounts::{address, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_VAULTS};
use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda;
use dad_tx::wire::Version;
use dad_venue::{Accounts, Address, Instruction, Leg, LegReq, Mode, Pool, Query, Venue, Walk};
use dad_wire::admin::Params;
use dad_wire::config::{ConfigMut, CANONICAL_T22_DENIED, CONFIG_LEN};
use dad_wire::consts::{CFG_FEE_PINNED, CFG_PAUSED, PROGRAM_ID};
use dad_wire::wire::{parse, PatchSource};

const TRADER: Address = address("trader");
const ANOTHER: Address = address("another wallet");
const FEES: Address = address("integrator");
const X: Address = address("coin x");
const Y: Address = address("coin y");

struct Facts(Vec<(Address, Fact)>);

impl WalletFacts for Facts {
    fn fact(&self, account: &Address) -> Fact {
        self.0
            .iter()
            .find(|(key, _)| key == account)
            .map_or(Fact::NotKnown, |(_, fact)| *fact)
    }
}

fn params() -> Params {
    Params {
        fee_authority: address("admin").to_bytes(),
        max_fee_bps: 1_000,
        max_slack_bps: 10_000,
        flags: 0,
        t22_denied_ext: CANONICAL_T22_DENIED,
    }
}

/// A deploy whose config has a row for each of `venues`, in that order.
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

fn deploy() -> Deploy {
    deploy_with(&[&KIT_VAULTS], &params())
}

/// The kit's pools: X against wrapped SOL, Y against X.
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

/// An exact-in step of `amount` of `input` on `pool`, as the search
/// prices it.
fn step(pool: &dyn Pool, accounts: &dyn Accounts, input: Address, amount: u64) -> Step {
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
    Step {
        pool: pool.key(),
        input,
        output: pool.pair().other(&input).unwrap().mint,
        amount_in: amount,
        amount_out: quoted.amount,
        fee_amount: quoted.fee_amount,
        fee_mint: quoted.fee_mint,
        walk: Walk::WIDEST,
        walk_steps: quoted.walk_steps,
        ..Step::default()
    }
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
        rent: 6_960,
    }
}

fn built(pools: &[&dyn Pool], chain: &Chain, steps: &[Step], req: &Request<'_>) -> Built {
    let plan: Vec<PlannedStep<'_>> = pools
        .iter()
        .zip(steps)
        .map(|(pool, step)| PlannedStep {
            pool: *pool,
            accounts: chain,
            step,
        })
        .collect();
    let routes = [Planned {
        steps: &plan,
        share_bps: 10_000,
    }];
    build(&routes, req, &mut BuildScratch::new()).unwrap()
}

fn swap_of(built: &Built) -> &Instruction {
    &built.instructions[usize::from(built.swaps[0])]
}

/// Each step's leg as its module builds it for `req`, exact in, the last
/// for the recipient: what a caller that builds its own transaction holds.
fn legs(pools: &[&dyn Pool], chain: &Chain, steps: &[Step], req: &Request<'_>) -> Vec<Leg> {
    pools
        .iter()
        .zip(steps)
        .enumerate()
        .map(|(at, (pool, step))| {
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
            pool.leg(&leg_req, chain, &CLOCK).unwrap()
        })
        .collect()
}

fn wire_legs<'a>(pools: &[&dyn Pool], legs: &'a [Leg], steps: &[Step]) -> Vec<SwapLeg<'a>> {
    pools
        .iter()
        .zip(legs)
        .zip(steps)
        .map(|((pool, leg), step)| {
            SwapLeg::of(pool.info().id, leg, step.amount_in, step.amount_out)
        })
        .collect()
}

fn end(mint: Address) -> End<'static> {
    End {
        mint,
        token_program: TOKEN_PROGRAM,
        mint_data: None,
    }
}

fn route<'a>(built: &Built, intermediates: &'a [Intermediate]) -> SwapRoute<'a> {
    SwapRoute {
        payer: TRADER,
        recipient: TRADER,
        input: end(WRAPPED_SOL_MINT),
        output: end(Y),
        spend: Spend::Exactly(built.max_amount_in),
        min_out: built.min_return,
        slippage_bps: 50,
        strict: false,
        fee: None,
        intermediates,
    }
}

/// **The instruction a caller writes from its own legs is the one the
/// build writes**, byte for byte: SOL to X to Y, the account in the middle
/// known or created in the transaction, for the trader or another
/// recipient, with the integrator's fee on the input; one step alone.
#[test]
fn legs_encoded_by_their_caller_are_the_builds_own_instruction() {
    let m = market();
    let deploy = deploy();
    let config = SwapConfig::read(&deploy).unwrap();
    let first = step(&*m.sol_x, &m.chain, WRAPPED_SOL_MINT, 2_000_000_000);
    let second = step(&*m.x_y, &m.chain, X, first.amount_out);
    let steps = [first, second];
    let pools: [&dyn Pool; 2] = [&*m.sol_x, &*m.x_y];
    let middle = pda::ata(&TRADER, &TOKEN_PROGRAM, &X).unwrap();
    // A caller's memory of the accounts derived, kept across the routes.
    let mut kept = pda::Atas::default();
    for (fact, recipient, fee) in [
        (Fact::NotKnown, TRADER, None),
        (Fact::Absent, TRADER, None),
        (Fact::Exists, ANOTHER, None),
        (
            Fact::NotKnown,
            TRADER,
            Some(Fee {
                wallet: FEES,
                bps: 20,
                on_input: true,
                priced: None,
            }),
        ),
    ] {
        let facts = Facts(vec![(middle, fact)]);
        let req = Request {
            recipient,
            fee,
            ..request(&deploy, &facts)
        };
        let built = built(&pools, &m.chain, &steps, &req);
        let legs = legs(&pools, &m.chain, &steps, &req);
        let mut wire = wire_legs(&pools, &legs, &steps);
        let intermediates =
            [Intermediate::ata(&TRADER, &X, &TOKEN_PROGRAM, fact == Fact::Absent).unwrap()];
        let swap_route = SwapRoute {
            recipient,
            fee: fee.map(|fee| SwapFee {
                account: pda::ata(&fee.wallet, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT).unwrap(),
                wallet: fee.wallet,
                bps: fee.bps,
                on_input: fee.on_input,
            }),
            ..route(&built, &intermediates)
        };
        let ours = encode_swap(&config, &swap_route, &mut wire).unwrap();
        assert_eq!(ours, *swap_of(&built), "{fact:?}, {recipient}, {fee:?}");
        // With the caller's memory, its accounts derived or remembered:
        // the same instruction.
        for _ in 0..2 {
            let mut wire = wire_legs(&pools, &legs, &steps);
            assert_eq!(
                encode_swap_in(&config, &swap_route, &mut wire, &mut kept).as_ref(),
                Ok(&ours),
                "{fact:?}, {recipient}, {fee:?}"
            );
        }
    }

    // One step: SOL to X.
    let facts = Facts(Vec::new());
    let req = request(&deploy, &facts);
    let alone = [step(&*m.sol_x, &m.chain, WRAPPED_SOL_MINT, 700_000_000)];
    let built = built(&[&*m.sol_x], &m.chain, &alone, &req);
    let legs = legs(&[&*m.sol_x], &m.chain, &alone, &req);
    let mut wire = wire_legs(&[&*m.sol_x], &legs, &alone);
    let ours = encode_swap(
        &config,
        &SwapRoute {
            output: end(X),
            ..route(&built, &[])
        },
        &mut wire,
    )
    .unwrap();
    assert_eq!(ours, *swap_of(&built));

    // Owned bytes are moved into the instruction, borrowed ones copied:
    // the same instruction.
    let mut owned: Vec<SwapLeg<'_>> = wire_legs(&[&*m.sol_x], &legs, &alone)
        .into_iter()
        .map(|leg| SwapLeg {
            data: Cow::Owned(leg.data.to_vec()),
            ..leg
        })
        .collect();
    assert_eq!(
        encode_swap(
            &config,
            &SwapRoute {
                output: end(X),
                ..route(&built, &[])
            },
            &mut owned
        ),
        Ok(ours)
    );
}

/// **A leg whose venue reads its amount masked is written masked**: the
/// second leg's data carries `amount ^ mask` where it says its input is
/// (`Leg::amount_in_mask`), and its step patches the running input with
/// that mask (`RUNNING_IN` with XOR), expecting the amount unmasked as the
/// program reads it back. Its floor is the row's, as unmasked; the first
/// leg's step and the rest of the instruction are as before, and the
/// instruction is the patch's mask longer, 8 bytes.
#[test]
fn a_masked_amount_is_patched_through_its_mask() {
    const MASK: u64 = 0xc3ea_bae3_ff2e_ff3b;
    let m = market();
    let deploy = deploy();
    let config = SwapConfig::read(&deploy).unwrap();
    let first = step(&*m.sol_x, &m.chain, WRAPPED_SOL_MINT, 2_000_000_000);
    let second = step(&*m.x_y, &m.chain, X, first.amount_out);
    let steps = [first, second];
    let pools: [&dyn Pool; 2] = [&*m.sol_x, &*m.x_y];
    let facts = Facts(Vec::new());
    let req = request(&deploy, &facts);
    let built = built(&pools, &m.chain, &steps, &req);
    let intermediates = [Intermediate::ata(&TRADER, &X, &TOKEN_PROGRAM, false).unwrap()];
    let swap_route = route(&built, &intermediates);

    let plain = legs(&pools, &m.chain, &steps, &req);
    let mut masked = plain.clone();
    let at = usize::from(masked[1].amount_in_at.unwrap());
    let place = &mut masked[1].swap.data[at..at + 8];
    let amount = u64::from_le_bytes(place.try_into().unwrap());
    assert_eq!(amount, steps[1].amount_in);
    place.copy_from_slice(&(amount ^ MASK).to_le_bytes());
    masked[1].amount_in_mask = Some(MASK);

    let unmasked =
        encode_swap(&config, &swap_route, &mut wire_legs(&pools, &plain, &steps)).unwrap();
    assert_eq!(unmasked, *swap_of(&built));
    let ours = encode_swap(
        &config,
        &swap_route,
        &mut wire_legs(&pools, &masked, &steps),
    )
    .unwrap();
    assert_eq!(ours.data.len(), unmasked.data.len() + 8);

    // Each step's patches: what it writes, its mask, where, and what it expects.
    type Patches = Vec<(PatchSource, Option<u64>, u16, u64)>;
    let patches = |ix: &Instruction| -> Vec<Patches> {
        let view = parse(&ix.data, ix.accounts.len()).unwrap();
        view.steps()
            .map(|s| {
                s.patches()
                    .map(|p| (p.source, p.xor_mask, p.off, p.expect))
                    .collect()
            })
            .collect()
    };
    let (before, after) = (patches(&unmasked), patches(&ours));
    assert_eq!(after[0], before[0]);
    let at = at as u16;
    let running = after[1]
        .iter()
        .find(|p| p.0 == PatchSource::RunningIn)
        .copied();
    assert_eq!(
        running,
        Some((PatchSource::RunningIn, Some(MASK), at, steps[1].amount_in))
    );
    let floors = |p: &Patches| -> Patches {
        p.iter()
            .filter(|p| p.0 != PatchSource::RunningIn)
            .copied()
            .collect()
    };
    assert_eq!(floors(&after[1]), floors(&before[1]));
    assert!(!floors(&after[1]).is_empty());
}

/// **What the program is held to**, read back: the seed and the source's
/// box of each spend, the payer's room the sum of the rent the legs take
/// inside the instruction up to its cap, a leg that pays native SOL rated
/// net of the rent of its call.
#[test]
fn the_spend_and_the_rent_are_in_the_claims() {
    let m = market();
    let deploy = deploy();
    let config = SwapConfig::read(&deploy).unwrap();
    let facts = Facts(Vec::new());
    let req = request(&deploy, &facts);
    let steps = [step(&*m.sol_x, &m.chain, WRAPPED_SOL_MINT, 700_000_000)];
    let built = built(&[&*m.sol_x], &m.chain, &steps, &req);
    let legs = legs(&[&*m.sol_x], &m.chain, &steps, &req);
    let source = pda::ata(&TRADER, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT).unwrap();
    for (spend, (lo, hi)) in [
        (Spend::Exactly(700_000_000), (-700_000_000, -700_000_000)),
        (Spend::AtMost(700_000_000), (-700_000_000, 0)),
    ] {
        for (rent, room) in [
            (0, 0),
            (2_039_280, 2_039_280),
            (PAYER_RENT_CAP + 1, PAYER_RENT_CAP),
        ] {
            let mut wire = wire_legs(&[&*m.sol_x], &legs, &steps);
            wire[0].rent_in_swap = rent;
            let ix = encode_swap(
                &config,
                &SwapRoute {
                    output: end(X),
                    spend,
                    ..route(&built, &[])
                },
                &mut wire,
            )
            .unwrap();
            let view = parse(&ix.data, ix.accounts.len()).unwrap();
            assert_eq!(view.amount_in(), 700_000_000);
            let claims: Vec<_> = view
                .claims()
                .map(|claim| {
                    (
                        ix.accounts[usize::from(claim.acct_ix)].pubkey,
                        claim.lo,
                        claim.hi,
                    )
                })
                .collect();
            assert_eq!(claims[0], (source, lo, hi), "{spend:?}");
            assert_eq!(claims[2], (TRADER, -(room as i64), i64::MAX), "{rent}");
        }
    }
    // A leg that pays the payer's own lamports, with rent in its call: its
    // rate is net of that rent, and the floor at that end lets it through.
    let native = |rent: u64, out: u64| {
        let mut wire = wire_legs(&[&*m.sol_x], &legs, &steps);
        wire[0].destination = TRADER;
        wire[0].rent_in_swap = rent;
        wire[0].amount_out = out;
        encode_swap(
            &config,
            &SwapRoute {
                output: end(X),
                ..route(&built, &[])
            },
            &mut wire,
        )
    };
    let rate = |ix: &Instruction| {
        let view = parse(&ix.data, ix.accounts.len()).unwrap();
        let step = view.steps().next().unwrap();
        (step.rate_num_raw, step.rate_den_raw)
    };
    let out = steps[0].amount_out;
    let netted = native(1_000_000, out).unwrap();
    assert_eq!(rate(&netted), rate(&native(0, out - 1_000_000).unwrap()));
    let floor = parse(&netted.data, netted.accounts.len())
        .unwrap()
        .claims()
        .nth(1)
        .unwrap();
    assert_eq!(
        (netted.accounts[usize::from(floor.acct_ix)].pubkey, floor.lo),
        (TRADER, built.min_return as i64 - 1_000_000)
    );
    assert_eq!(
        native(out, out),
        Err(Declined::Wire(
            "a native leg delivers less than the rent its call takes"
        ))
    );
}

/// **What the build declines, the caller's legs are declined for**, with
/// the build's word: the program paused, a venue with no row, more legs
/// than a route has, a leg of nothing, a native leg with rent in its call
/// before another, legs that do not chain, a mint the config denies at an
/// end, a fee for another wallet than the one the config pins, or past
/// its ceiling, a source that spends nothing.
#[test]
fn the_builds_rules_hold_for_the_callers_legs() {
    let m = market();
    let deploy = deploy();
    let config = SwapConfig::read(&deploy).unwrap();
    let facts = Facts(Vec::new());
    let req = request(&deploy, &facts);
    let first = step(&*m.sol_x, &m.chain, WRAPPED_SOL_MINT, 2_000_000_000);
    let second = step(&*m.x_y, &m.chain, X, first.amount_out);
    let steps = [first, second];
    let pools: [&dyn Pool; 2] = [&*m.sol_x, &*m.x_y];
    let built = built(&pools, &m.chain, &steps, &req);
    let legs = legs(&pools, &m.chain, &steps, &req);
    let middle = [Intermediate::ata(&TRADER, &X, &TOKEN_PROGRAM, false).unwrap()];
    let base = route(&built, &middle);
    let encode =
        |config: &SwapConfig<'_>, route: &SwapRoute<'_>, edit: &dyn Fn(&mut Vec<SwapLeg<'_>>)| {
            let mut wire = wire_legs(&pools, &legs, &steps);
            edit(&mut wire);
            encode_swap(config, route, &mut wire)
        };
    let keep = |_: &mut Vec<SwapLeg<'_>>| {};
    assert_eq!(encode(&config, &base, &keep), Ok(swap_of(&built).clone()));

    let paused = deploy_with(
        &[&KIT_VAULTS],
        &Params {
            flags: CFG_PAUSED,
            ..params()
        },
    );
    assert_eq!(
        encode(&SwapConfig::read(&paused).unwrap(), &base, &keep),
        Err(Declined::RouterConfig("the swap program is paused"))
    );
    let empty = deploy_with(&[], &params());
    assert_eq!(
        encode(&SwapConfig::read(&empty).unwrap(), &base, &keep),
        Err(Declined::VenueNotAllowed(KIT_VAULTS.info().id))
    );
    assert_eq!(
        encode(&config, &base, &|wire| {
            while wire.len() <= MAX_STEPS {
                wire.push(wire[1].clone());
            }
        }),
        Err(Declined::ProgramHopLimit)
    );
    assert_eq!(
        encode(&config, &base, &|wire| wire[1].amount_out = 0),
        Err(Declined::Unbuildable("a step of nothing"))
    );
    assert_eq!(
        encode(&config, &base, &|wire| {
            wire[0].destination = TRADER;
            wire[0].rent_in_swap = 1;
        }),
        Err(Declined::Unbuildable(
            "a native leg takes rent in its call before another leg"
        ))
    );
    assert_eq!(
        encode(&config, &base, &|wire| wire[1].source =
            address("elsewhere")),
        Err(Declined::Wire(
            "two legs do not chain, and the gap is not wrapped SOL"
        ))
    );
    // Default account state, frozen: in the reference mask.
    let frozen = mint_2022_with(6, &[2]);
    let open = mint_2022_with(6, &[1]);
    for (data, denied) in [(&frozen, true), (&open, false)] {
        assert_eq!(config.denies_mint(data), denied);
        let output = End {
            mint: Y,
            token_program: TOKEN_2022_PROGRAM,
            mint_data: Some(data),
        };
        let answer = encode(&config, &SwapRoute { output, ..base }, &keep);
        if denied {
            assert_eq!(answer, Err(Declined::Wire("MintExtensionDenied")));
        } else {
            // Past the mask, the gate: the leg pays the classic account.
            assert_eq!(
                answer,
                Err(Declined::Wire(
                    "an end's account is not the associated account the program checks"
                ))
            );
        }
    }
    let fee = SwapFee {
        account: pda::ata(&FEES, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT).unwrap(),
        wallet: FEES,
        bps: 20,
        on_input: true,
    };
    let pinned = deploy_with(
        &[&KIT_VAULTS],
        &Params {
            flags: CFG_FEE_PINNED,
            ..params()
        },
    );
    let with_fee = SwapRoute {
        fee: Some(fee),
        ..base
    };
    assert_eq!(
        encode(&SwapConfig::read(&pinned).unwrap(), &with_fee, &keep),
        Err(Declined::PlatformFee(
            "the deploy's config takes the fee only for its own fee authority"
        ))
    );
    assert_eq!(
        encode(
            &config,
            &SwapRoute {
                fee: Some(SwapFee { bps: 1_001, ..fee }),
                ..base
            },
            &keep
        ),
        Err(Declined::PlatformFee(
            "the deploy's config takes no fee this high"
        ))
    );
    assert_eq!(
        encode(
            &config,
            &SwapRoute {
                spend: Spend::Exactly(0),
                ..base
            },
            &keep
        ),
        Err(Declined::Wire("the source's box spends nothing"))
    );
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

/// **The config as the program reads it**: its pause, its rows by slot,
/// the row of a program only at its venue's number, the ceilings and the
/// mask; and a config of another length or layout is not read.
#[test]
fn the_config_reads_as_the_program_reads_it() {
    let deploy = deploy();
    let config = SwapConfig::read(&deploy).unwrap();
    assert!(!config.paused());
    assert!(config.guarded());
    assert!(!config.fee_pinned());
    assert_eq!(config.fee_authority(), address("admin"));
    assert_eq!(config.max_fee_bps(), 1_000);
    assert_eq!(config.max_slack_bps(), 10_000);
    assert_eq!(config.t22_denied_ext(), CANONICAL_T22_DENIED);
    assert_eq!(*config.deploy(), deploy);
    let info = KIT_VAULTS.info();
    let rows: Vec<_> = config.rows().collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, 0);
    assert_eq!(rows[0].1.program_id, info.program.to_bytes());
    assert_eq!(config.row(&info.program, info.id), Some(rows[0]));
    let another = dad_venue::VenueId(info.id.0 + 1);
    assert_eq!(config.row(&info.program, another), None);
    assert_eq!(config.row(&address("no venue"), info.id), None);
    assert!(!config.denies_mint(&dad_testkit::accounts::Mint::spl(6).bytes()));

    let short = Deploy {
        config_data: deploy.config_data[..CONFIG_LEN - 1].to_vec(),
        ..deploy.clone()
    };
    assert!(matches!(
        SwapConfig::read(&short),
        Err(Declined::RouterConfig(_))
    ));
}
