//! **A route as the router builds it, run on the bench**: the `swap`
//! program's own executable, the build mainnet runs, and the venues'
//! programs, on recorded pools.
//!
//! Two recorded cases share one bench: SOL against USDC on a Meteora DLMM
//! pool, and a coin against USDC on a PumpSwap pool, both at the first
//! case's clock. The `swap` program is loaded from its own case
//! (`swap-deploy`, the program alone) at its address, with a config its
//! admin would write from the two modules' own rows (`Venue::row`): a
//! deploy of the same build at its own config, as anyone can make one.
//!
//! Each route is priced by the modules on the bench's accounts, built by
//! `dad_assembler::build` (exact-in with no slippage, the exact-out at 50
//! basis points, which its pin needs for a margin), for a wallet whose
//! accounts the request reads off the bench, and sent as built (the
//! version 0 form of the same instructions: the compute limit as an
//! instruction). The program runs it and the route pays its quote to the
//! atom; a quote one atom over what the venues pay is refused by the
//! program.

use std::sync::Arc;

use dad_assembler::{
    build, envelope_units, BuildScratch, BuildShape, Built, Declined, Deploy, Fact, Form, Planned,
    PlannedStep, Priority, Request, WalletFacts,
};
use dad_conformance::bench::Chain;
use dad_conformance::pairs::held_by;
use dad_conformance::proof::{is_the_venues, programs_dir, quote, recorded};
use dad_conformance::{Bench, Case};
use dad_search::route::Step;
use dad_token::address::WRAPPED_SOL_MINT;
use dad_tx::exact_out::pin;
use dad_tx::wire::Version;
use dad_venue::{max_in, Accounts, Address, Held, Mode, Pool, Role, Venue, Walk};
use dad_wire::admin::Params;
use dad_wire::config::{ConfigMut, CANONICAL_T22_DENIED, CONFIG_LEN};
use dad_wire::consts::PROGRAM_ID;
use dad_wire::SwapError;
use solana_account::Account as Stored;

/// The deploy's program data, as the recorded case says it is long.
const PROGRAM_BYTES: u32 = 80_040;

fn case(name: &str) -> (Case, Bench) {
    recorded(name)
        .into_iter()
        .find(|(found, ..)| found == name)
        .map(|(_, case, bench)| (case, bench))
        .unwrap_or_else(|| panic!("no case {name}"))
}

/// Puts `case`'s programs and accounts on `bench`, but those it holds;
/// the `swap` program as its source builds it.
fn add(bench: &mut Bench, case: &Case, held: &Case) {
    for (address, program) in &case.programs {
        if !held.programs.contains_key(address) {
            let executable =
                dad_conformance::prove::loaded(address, program, &programs_dir()).unwrap();
            bench
                .svm
                .add_program_with_loader(*address, &executable, program.loader)
                .unwrap();
        }
    }
    for (address, account) in &case.accounts {
        if !held.accounts.contains_key(address) {
            let stored = Stored {
                lamports: account.lamports,
                data: account.data.clone(),
                owner: account.owner,
                executable: false,
                rent_epoch: u64::MAX,
            };
            bench.svm.set_account(*address, stored).unwrap();
        }
    }
}

fn pool_of(case: &Case, bench: &Bench, venue: &dyn Venue) -> Arc<dyn Pool> {
    // Of an account that trades several pairs, one whose mints are held.
    let candidate = case
        .accounts
        .iter()
        .filter(|(_, a)| venue.info().role(&a.owner, &a.data) == Some(Role::Pool))
        .find_map(|(key, _)| held_by(venue, case, key).into_iter().next())
        .expect("a pool");
    venue.open(&candidate, &bench.chain()).unwrap()
}

/// **The deploy, with a row for each of `venues`** in that order, its
/// config put on the bench at the program's config address.
fn deploy(bench: &mut Bench, venues: &[&dyn Venue]) -> Deploy {
    let (config, bump) = dad_wire::pda::config_pda(&PROGRAM_ID);
    let mut data = vec![0u8; CONFIG_LEN];
    let mut written = ConfigMut::new(&mut data).unwrap();
    written.init(bench.trader.as_array(), bump);
    written.set_params(&Params {
        fee_authority: [0xad; 32],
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
    let program = Address::new_from_array(PROGRAM_ID);
    let config = Address::new_from_array(config);
    let lamports = bench.svm.minimum_balance_for_rent_exemption(CONFIG_LEN);
    bench
        .svm
        .set_account(
            config,
            Stored {
                lamports,
                data: data.clone(),
                owner: program,
                executable: false,
                rent_epoch: u64::MAX,
            },
        )
        .unwrap();
    Deploy {
        program,
        config,
        config_data: data,
        program_bytes: PROGRAM_BYTES,
    }
}

/// The bench, with the two pools and the `swap` program on it.
struct Route {
    bench: Bench,
    dlmm: Arc<dyn Pool>,
    pumpswap: Arc<dyn Pool>,
    usdc: Address,
    coin: Address,
    rent: u64,
}

fn route() -> Route {
    let (first, mut bench) = case("meteora-dlmm-sol-usdc");
    let (second, _) = case("pumpswap-usdc");
    let (swap, _) = case("swap-deploy");
    add(&mut bench, &second, &first);
    add(&mut bench, &swap, &first);
    let dlmm = pool_of(&first, &bench, &dad_venue_meteora_dlmm::MODULE);
    let pumpswap = pool_of(&second, &bench, &dad_venue_pumpswap::MODULE);
    let usdc = dlmm.pair().other(&WRAPPED_SOL_MINT).unwrap().mint;
    let coin = pumpswap.pair().other(&usdc).unwrap().mint;
    Route {
        bench,
        dlmm,
        pumpswap,
        usdc,
        coin,
        rent: first.rent_lamports_per_byte,
    }
}

/// **What the request knows of the wallet**: read off the bench, which is
/// the whole chain of the proof, in this request: an account it holds is
/// there, any other is not.
struct ReadNow<'a>(Chain<'a>);

impl WalletFacts for ReadNow<'_> {
    fn fact(&self, account: &Address) -> Fact {
        match self.0.get(account) {
            Held::Present(_) => Fact::Exists,
            Held::Absent | Held::NotHeld => Fact::Absent,
        }
    }
}

/// A step priced on the bench: `amount` of `input` in, or of the other
/// mint out.
fn step(bench: &Bench, pool: &dyn Pool, input: Address, amount: u64, mode: Mode) -> Step {
    let quoted = quote(bench, pool, &input, amount, mode, Walk::WIDEST).unwrap();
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

/// The route built for the bench's trader, with no slippage, in version
/// 0 and in version 1; the two carry the same instructions but for the
/// compute budget's, which version 1 says in its header.
fn built(
    r: &Route,
    deploy: &Deploy,
    pools: &[&dyn Pool],
    steps: &[Step],
    mode: Mode,
) -> Result<Built, Declined> {
    built_on(&r.bench, r.rent, deploy, pools, steps, mode)
}

fn built_on(
    bench: &Bench,
    rent: u64,
    deploy: &Deploy,
    pools: &[&dyn Pool],
    steps: &[Step],
    mode: Mode,
) -> Result<Built, Declined> {
    let chain = bench.chain();
    let facts = ReadNow(bench.chain());
    let clock = bench.clock();
    let planned: Vec<PlannedStep<'_>> = pools
        .iter()
        .zip(steps)
        .map(|(pool, step)| PlannedStep {
            pool: *pool,
            accounts: &chain,
            step,
        })
        .collect();
    let routes = [Planned {
        steps: &planned,
        share_bps: 10_000,
    }];
    let req = |version| Request {
        trader: bench.trader,
        recipient: bench.trader,
        payer: bench.payer,
        mode,
        slippage_bps: 0,
        min_profit: None,
        fee: None,
        tip: None,
        priority: Priority::None,
        wrap_sol: true,
        version,
        deploy,
        images: &[],
        blockhash: None,
        wallet: &facts,
        clock: &clock,
        rent,
    };
    let v1 = build(&routes, &req(Version::V1), &mut BuildScratch::new())?;
    let v0 = build(&routes, &req(Version::V0), &mut BuildScratch::new())?;
    assert_eq!(v0.instructions[1..], v1.instructions[..]);
    assert_eq!(v0.compute_units, v1.compute_units);
    Ok(v0)
}

/// What the trader's token account of `mint` gained.
fn gained(
    r: &Route,
    outcome: &dad_conformance::Outcome,
    mint: &Address,
    program: &Address,
) -> i128 {
    let account = dad_token::pda::ata(&r.bench.trader, program, mint).unwrap();
    outcome.token_delta(&account)
}

/// **What the `swap` instruction burnt itself**, from the runtime's
/// lines: what its program logged it consumed, less what each program it
/// called logged it consumed (the venues' calls, which the legs declare).
/// A program it called that logs no units (one of the runtime's own) is
/// counted as the swap's: its burn is inside the swap's and cannot be told
/// apart. `None` where the swap logged no units.
fn own_burn(logs: &[String], program: &Address) -> Option<u64> {
    let invoke = format!("Program {program} invoke [1]");
    let at = logs.iter().position(|line| *line == invoke)?;
    // The calls open under the swap, each with the units it logged.
    let mut frames: Vec<Option<u64>> = vec![None];
    let mut children = 0u64;
    for line in &logs[at + 1..] {
        let Some(rest) = line.strip_prefix("Program ") else {
            continue;
        };
        if rest.contains(" invoke [") {
            frames.push(None);
        } else if let Some((_, after)) = rest.split_once(" consumed ") {
            if let Some(top) = frames.last_mut() {
                *top = after
                    .split_once(' ')
                    .and_then(|(units, _)| units.parse().ok());
            }
        } else if rest.ends_with(" success") || rest.contains(" failed: ") {
            let units = frames.pop()?;
            match frames.len() {
                0 => return units.map(|own| own.saturating_sub(children)),
                1 => children += units.unwrap_or(0),
                _ => {}
            }
        }
    }
    None
}

/// The swap's own burn is read off its lines, a call of the runtime's own
/// that logs no units among them.
#[test]
fn the_swaps_own_burn_is_read_off_its_lines() {
    let swap = Address::new_from_array(PROGRAM_ID);
    let lines = [
        "Program ComputeBudget111111111111111111111111111111 invoke [1]".to_string(),
        "Program ComputeBudget111111111111111111111111111111 success".to_string(),
        format!("Program {swap} invoke [1]"),
        "Program 11111111111111111111111111111111 invoke [2]".to_string(),
        "Program 11111111111111111111111111111111 success".to_string(),
        "Program LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo invoke [2]".to_string(),
        "Program TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA invoke [3]".to_string(),
        "Program TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA consumed 105 of 90000 compute units"
            .to_string(),
        "Program TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA success".to_string(),
        "Program LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo consumed 30000 of 100000 compute units"
            .to_string(),
        "Program LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo success".to_string(),
        format!("Program {swap} consumed 42000 of 200000 compute units"),
        format!("Program {swap} success"),
    ];
    assert_eq!(own_burn(&lines, &swap), Some(12_000));
    assert_eq!(own_burn(&lines[..5], &swap), None);
}

/// **What the build declares for the `swap` instruction itself**, on the
/// bench's accounts: the model the compute limit counts it at.
fn declared_envelope(bench: &Bench, built: &Built) -> u64 {
    let at = usize::from(built.swaps[0]);
    let swap = &built.instructions[at];
    let chain = bench.chain();
    u64::from(envelope_units(
        swap,
        built.instructions.len() - at - 1,
        &|key| match chain.get(key) {
            Held::Present(account) => Some(account.data.len()),
            Held::Absent | Held::NotHeld => None,
        },
        &|mint| match chain.get(mint) {
            Held::Present(account) => {
                Some((account.owner, dad_wire::budget::tlv_entries(&account.data)))
            }
            Held::Absent | Held::NotHeld => None,
        },
    ))
}

/// **One step and two, exact-in, through the `swap` program**: each runs
/// on the bench and the trader receives the last step's quote to the
/// atom; the account in the middle, made by the transaction, is closed
/// after it; the wrapped SOL the route was fed from is closed too; the
/// compute the transaction burnt is under the limit it declares. A quote
/// one atom over what the venues pay is refused by the program.
#[test]
fn a_route_through_the_swap_program_pays_its_quote() {
    let mut r = route();
    let venues: [&dyn Venue; 2] = [&dad_venue_meteora_dlmm::MODULE, &dad_venue_pumpswap::MODULE];
    let deploy = deploy(&mut r.bench, &venues);
    let sol = 250_000_000;
    let one = step(&r.bench, &*r.dlmm, WRAPPED_SOL_MINT, sol, Mode::ExactIn);
    let two = step(
        &r.bench,
        &*r.pumpswap,
        r.usdc,
        one.amount_out,
        Mode::ExactIn,
    );
    let usdc_program = r.dlmm.pair().side(&r.usdc).unwrap().token_program;
    let coin_program = r.pumpswap.pair().side(&r.coin).unwrap().token_program;
    let wrapped = dad_token::pda::ata(
        &r.bench.trader,
        &dad_token::address::TOKEN_PROGRAM,
        &WRAPPED_SOL_MINT,
    )
    .unwrap();
    let middle = dad_token::pda::ata(&r.bench.trader, &usdc_program, &r.usdc).unwrap();

    // One step.
    let alone = built(&r, &deploy, &[&*r.dlmm], &[one], Mode::ExactIn).unwrap();
    assert_eq!(
        (alone.form, alone.shape),
        (Form::Route, BuildShape::TokenExactIn)
    );
    let mut bench = r.bench.clone();
    let outcome = bench.send(&alone.instructions).unwrap();
    assert_eq!(
        gained(&r, &outcome, &r.usdc, &usdc_program),
        i128::from(one.amount_out)
    );
    assert!(outcome.compute_units <= u64::from(alone.compute_units));
    let (own, declared) = (
        own_burn(&outcome.logs, &deploy.program).expect("the swap logged its units"),
        declared_envelope(&r.bench, &alone),
    );
    assert!(
        own <= declared,
        "the swap instruction burnt {own}, declared {declared}"
    );
    assert!(bench.account(&wrapped).is_none());

    // Two steps.
    let route = built(
        &r,
        &deploy,
        &[&*r.dlmm, &*r.pumpswap],
        &[one, two],
        Mode::ExactIn,
    )
    .unwrap();
    let mut bench = r.bench.clone();
    let outcome = bench.send(&route.instructions).unwrap();
    assert_eq!(
        gained(&r, &outcome, &r.coin, &coin_program),
        i128::from(two.amount_out)
    );
    assert!(
        outcome.compute_units <= u64::from(route.compute_units),
        "{} {}",
        outcome.compute_units,
        route.compute_units
    );
    let (own, declared) = (
        own_burn(&outcome.logs, &deploy.program).expect("the swap logged its units"),
        declared_envelope(&r.bench, &route),
    );
    assert!(
        own <= declared,
        "the swap instruction burnt {own}, declared {declared}"
    );
    assert!(
        bench.account(&middle).is_none(),
        "the middle account is closed"
    );
    assert!(bench.account(&wrapped).is_none());
    // Only the payer signed.
    assert_eq!(outcome.signers, [r.bench.payer]);

    // One atom over what the second venue pays: the program refuses.
    let over = Step {
        amount_out: two.amount_out + 1,
        ..two
    };
    let greedy = built(
        &r,
        &deploy,
        &[&*r.dlmm, &*r.pumpswap],
        &[one, over],
        Mode::ExactIn,
    )
    .unwrap();
    let mut bench = r.bench.clone();
    let refused = bench.send(&greedy.instructions).unwrap_err();
    // The venue paid its quote, an atom under the floor the program
    // holds the destination to.
    assert!(
        is_the_venues(&refused, &deploy.program, SwapError::ClaimBelowFloor.code()),
        "{refused}"
    );
}

/// **An exact-out route of two steps, its first leg pinned**: the DLMM
/// leg is the venue's pinned-output instruction, asked for what the
/// PumpSwap step needs and `dad_tx::exact_out`'s margin; the PumpSwap leg
/// swaps exactly what it delivered. The trader receives at least the
/// coin asked, exactly what PumpSwap pays for the pin; the SOL spent is
/// what the pinned leg costs, under the cap.
#[test]
fn an_exact_out_route_pins_its_first_leg_and_pays_what_it_asked() {
    let mut r = route();
    let venues: [&dyn Venue; 2] = [&dad_venue_meteora_dlmm::MODULE, &dad_venue_pumpswap::MODULE];
    let deploy = deploy(&mut r.bench, &venues);
    // What 0.25 SOL buys of the coin, asked exactly.
    let sold = step(
        &r.bench,
        &*r.dlmm,
        WRAPPED_SOL_MINT,
        250_000_000,
        Mode::ExactIn,
    );
    let asked = step(
        &r.bench,
        &*r.pumpswap,
        r.usdc,
        sold.amount_out,
        Mode::ExactIn,
    )
    .amount_out;
    let two = step(&r.bench, &*r.pumpswap, r.usdc, asked, Mode::ExactOut);
    let one = step(
        &r.bench,
        &*r.dlmm,
        WRAPPED_SOL_MINT,
        two.amount_in,
        Mode::ExactOut,
    );
    // The pin needs a slippage: build at 50 basis points.
    let chain = r.bench.chain();
    let facts = ReadNow(r.bench.chain());
    let clock = r.bench.clock();
    let steps = [one, two];
    let pools: [&dyn Pool; 2] = [&*r.dlmm, &*r.pumpswap];
    let planned: Vec<PlannedStep<'_>> = pools
        .iter()
        .zip(&steps)
        .map(|(pool, step)| PlannedStep {
            pool: *pool,
            accounts: &chain,
            step,
        })
        .collect();
    let req = Request {
        trader: r.bench.trader,
        recipient: r.bench.trader,
        payer: r.bench.payer,
        mode: Mode::ExactOut,
        slippage_bps: 50,
        min_profit: None,
        fee: None,
        tip: None,
        priority: Priority::None,
        wrap_sol: true,
        version: Version::V0,
        deploy: &deploy,
        images: &[],
        blockhash: None,
        wallet: &facts,
        clock: &clock,
        rent: r.rent,
    };
    let built = build(
        &[Planned {
            steps: &planned,
            share_bps: 10_000,
        }],
        &req,
        &mut BuildScratch::new(),
    )
    .unwrap();
    assert_eq!(built.shape, BuildShape::ExactOut);
    assert!(!built.spends_threshold);
    let cap = max_in(one.amount_in, 50);
    let pinned = pin(two.amount_in, 50, one.amount_in, cap).unwrap();
    let pays = quote(
        &r.bench,
        &*r.pumpswap,
        &r.usdc,
        pinned,
        Mode::ExactIn,
        Walk::WIDEST,
    )
    .unwrap()
    .amount;
    let costs = quote(
        &r.bench,
        &*r.dlmm,
        &WRAPPED_SOL_MINT,
        pinned,
        Mode::ExactOut,
        Walk::WIDEST,
    )
    .unwrap()
    .amount;
    assert!(pays >= asked && costs <= cap);
    let mut bench = r.bench.clone();
    let wrapped = dad_token::pda::ata(
        &r.bench.trader,
        &dad_token::address::TOKEN_PROGRAM,
        &WRAPPED_SOL_MINT,
    )
    .unwrap();
    let outcome = bench.send(&built.instructions).unwrap();
    let coin_program = r.pumpswap.pair().side(&r.coin).unwrap().token_program;
    assert_eq!(
        gained(&r, &outcome, &r.coin, &coin_program),
        i128::from(pays)
    );
    assert!(outcome.compute_units <= u64::from(built.compute_units));
    let (own, declared) = (
        own_burn(&outcome.logs, &deploy.program).expect("the swap logged its units"),
        declared_envelope(&r.bench, &built),
    );
    assert!(
        own <= declared,
        "the swap instruction burnt {own}, declared {declared}"
    );
    // The wrapped account was fed the cap and closed: what the pinned leg
    // did not take came back as SOL.
    assert!(bench.account(&wrapped).is_none());
    // What the pinned leg took is what DLMM says the pin costs: the
    // trader's lamports went down by that, the fee, and the rent of what
    // the transaction made and kept (the coin's account, and what the
    // PumpSwap leg declares it takes), which the build said.
    let trader = r.bench.trader;
    let kept: i128 = outcome
        .lamports
        .iter()
        .filter(|(key, (before, after))| **key != trader && *before == 0 && *after > 0)
        .map(|(_, (_, after))| i128::from(*after))
        .sum();
    assert_eq!(kept, i128::from(built.rent.retained()));
    assert_eq!(
        outcome.lamport_delta(&trader),
        -(i128::from(costs) + i128::from(outcome.fee) + kept),
    );
}

/// **A venue with no row, one step alone**: the deploy's config has no row
/// for DLMM, and a single DLMM step is sent as the venue's own instruction
/// with no `swap` program around it; it pays its quote. Two steps through
/// it are declined.
#[test]
fn a_step_with_no_row_is_sent_alone_and_pays_its_quote() {
    let mut r = route();
    let venues: [&dyn Venue; 1] = [&dad_venue_pumpswap::MODULE];
    let deploy = deploy(&mut r.bench, &venues);
    let one = step(
        &r.bench,
        &*r.dlmm,
        WRAPPED_SOL_MINT,
        250_000_000,
        Mode::ExactIn,
    );
    let two = step(
        &r.bench,
        &*r.pumpswap,
        r.usdc,
        one.amount_out,
        Mode::ExactIn,
    );
    assert_eq!(
        built(
            &r,
            &deploy,
            &[&*r.dlmm, &*r.pumpswap],
            &[one, two],
            Mode::ExactIn
        )
        .map(|b| b.form),
        Err(Declined::VenueNotAllowed(
            dad_venue_meteora_dlmm::MODULE.info().id
        ))
    );
    let alone = built(&r, &deploy, &[&*r.dlmm], &[one], Mode::ExactIn).unwrap();
    assert_eq!(alone.form, Form::Direct);
    assert!(alone
        .instructions
        .iter()
        .all(|ix| ix.program_id != deploy.program));
    let usdc_program = r.dlmm.pair().side(&r.usdc).unwrap().token_program;
    let mut bench = r.bench.clone();
    let outcome = bench.send(&alone.instructions).unwrap();
    assert_eq!(
        gained(&r, &outcome, &r.usdc, &usdc_program),
        i128::from(one.amount_out)
    );
    assert!(outcome.compute_units <= u64::from(alone.compute_units));
}

/// The two rows are written by the real `swap` program. It then invokes
/// Saber and feeds the actual USDC credit to the wrapper, whose instruction
/// has an input amount but no minimum of its own.
#[test]
fn a_saber_swap_and_wrap_pay_the_two_quotes() {
    let (first, mut bench) = case("saber-usdc-usdt");
    let (second, _) = case("add-decimals-usdc");
    let (swap, _) = case("swap-deploy");
    add(&mut bench, &second, &first);
    add(&mut bench, &swap, &first);
    let venues: [&dyn Venue; 2] = [&dad_venue_saber::MODULE, &dad_venue_add_decimals::MODULE];
    let mut deploy = deploy(&mut bench, &[]);
    let admin = dad_swap_admin::Deploy::at(deploy.program);
    for (slot, venue) in venues.into_iter().enumerate() {
        let row = venue.row().of(venue.info()).unwrap().encode();
        bench
            .send(&[admin.set_venue(bench.trader, slot as u8, &row)])
            .unwrap();
    }
    deploy.config_data = bench.account(&deploy.config).unwrap().data;

    let saber = pool_of(&first, &bench, venues[0]);
    let wrapper = pool_of(&second, &bench, venues[1]);
    let usdc: Address = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"
        .parse()
        .unwrap();
    let usdt = saber.pair().other(&usdc).unwrap().mint;
    let amount = 1_000_000;
    let trader = bench.trader;
    let token = dad_token::address::TOKEN_PROGRAM;
    let source = bench.fund(&trader, &usdt, &token, amount).unwrap();
    let one = step(&bench, &*saber, usdt, amount, Mode::ExactIn);
    let two = step(&bench, &*wrapper, usdc, one.amount_out, Mode::ExactIn);
    let middle = dad_token::pda::ata(&trader, &token, &usdc).unwrap();
    let destination = dad_token::pda::ata(&trader, &token, &two.output).unwrap();
    let route = built_on(
        &bench,
        first.rent_lamports_per_byte,
        &deploy,
        &[&*saber, &*wrapper],
        &[one, two],
        Mode::ExactIn,
    )
    .unwrap();
    assert_eq!(route.form, Form::Route);
    let outcome = bench.send(&route.instructions).unwrap();
    assert_eq!(outcome.token_delta(&source), -i128::from(amount));
    assert_eq!(outcome.token_delta(&middle), 0);
    assert_eq!(
        outcome.token_delta(&destination),
        i128::from(two.amount_out)
    );
    assert!(outcome.compute_units <= u64::from(route.compute_units));
}

/// **A Stabble swap and a Saber swap, their rows written by the admin's
/// `set_venue`, pay the two quotes**: USDT to USDC on a stabble
/// stable-swap pool, the USDC back to USDT on a Saber pool. The second
/// leg is fed what the first delivered, and nothing stays in the middle.
#[test]
fn a_stabble_swap_then_a_saber_swap_pay_the_two_quotes() {
    let (first, mut bench) = case("stabble-stable-usdt-usdc");
    let (second, _) = case("saber-usdc-usdt");
    let (swap, _) = case("swap-deploy");
    add(&mut bench, &second, &first);
    add(&mut bench, &swap, &first);
    let venues: [&dyn Venue; 2] = [&dad_venue_stabble_stable::MODULE, &dad_venue_saber::MODULE];
    let mut deploy = deploy(&mut bench, &[]);
    let admin = dad_swap_admin::Deploy::at(deploy.program);
    for (slot, venue) in venues.into_iter().enumerate() {
        let row = venue.row().of(venue.info()).unwrap().encode();
        bench
            .send(&[admin.set_venue(bench.trader, slot as u8, &row)])
            .unwrap();
    }
    deploy.config_data = bench.account(&deploy.config).unwrap().data;

    let stabble = pool_of(&first, &bench, venues[0]);
    let saber = pool_of(&second, &bench, venues[1]);
    let usdc: Address = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"
        .parse()
        .unwrap();
    let usdt = stabble.pair().other(&usdc).unwrap().mint;
    let amount = 1_000_000;
    let trader = bench.trader;
    let token = dad_token::address::TOKEN_PROGRAM;
    let source = bench.fund(&trader, &usdt, &token, amount).unwrap();
    let one = step(&bench, &*stabble, usdt, amount, Mode::ExactIn);
    let two = step(&bench, &*saber, usdc, one.amount_out, Mode::ExactIn);
    let middle = dad_token::pda::ata(&trader, &token, &usdc).unwrap();
    let route = built_on(
        &bench,
        first.rent_lamports_per_byte,
        &deploy,
        &[&*stabble, &*saber],
        &[one, two],
        Mode::ExactIn,
    )
    .unwrap();
    assert_eq!(route.form, Form::Route);
    let outcome = bench.send(&route.instructions).unwrap();
    // The trader's USDT account gives the amount and receives the second
    // leg's output.
    assert_eq!(
        outcome.token_delta(&source),
        i128::from(two.amount_out) - i128::from(amount)
    );
    assert_eq!(outcome.token_delta(&middle), 0);
    assert!(outcome.compute_units <= u64::from(route.compute_units));
}

/// **A Stabble weighted swap and a Stabble stable swap, their rows
/// written by the admin's `set_venue`, pay the two quotes**: USDC to SOL
/// on a weighted pool, the SOL to an LST on a stable-swap pool, both out
/// of the vault the two programs share.
#[test]
fn a_stabble_weighted_swap_then_a_stable_swap_pay_the_two_quotes() {
    let (first, mut bench) = case("stabble-weighted-usdc-sol");
    let (second, _) = case("stabble-stable-sol-lst");
    let (swap, _) = case("swap-deploy");
    add(&mut bench, &second, &first);
    add(&mut bench, &swap, &first);
    let venues: [&dyn Venue; 2] = [
        &dad_venue_stabble_weighted::MODULE,
        &dad_venue_stabble_stable::MODULE,
    ];
    let mut deploy = deploy(&mut bench, &[]);
    let admin = dad_swap_admin::Deploy::at(deploy.program);
    for (slot, venue) in venues.into_iter().enumerate() {
        let row = venue.row().of(venue.info()).unwrap().encode();
        bench
            .send(&[admin.set_venue(bench.trader, slot as u8, &row)])
            .unwrap();
    }
    deploy.config_data = bench.account(&deploy.config).unwrap().data;

    let weighted = pool_of(&first, &bench, venues[0]);
    let stable = pool_of(&second, &bench, venues[1]);
    let sol = dad_token::address::WRAPPED_SOL_MINT;
    let usdc = weighted.pair().other(&sol).unwrap().mint;
    let lst = stable.pair().other(&sol).unwrap();
    let amount = 1_000_000;
    let trader = bench.trader;
    let token = dad_token::address::TOKEN_PROGRAM;
    let source = bench.fund(&trader, &usdc, &token, amount).unwrap();
    let one = step(&bench, &*weighted, usdc, amount, Mode::ExactIn);
    let two = step(&bench, &*stable, sol, one.amount_out, Mode::ExactIn);
    let destination = dad_token::pda::ata(&trader, &lst.token_program, &lst.mint).unwrap();
    let route = built_on(
        &bench,
        first.rent_lamports_per_byte,
        &deploy,
        &[&*weighted, &*stable],
        &[one, two],
        Mode::ExactIn,
    )
    .unwrap();
    assert_eq!(route.form, Form::Route);
    let outcome = bench.send(&route.instructions).unwrap();
    assert_eq!(outcome.token_delta(&source), -i128::from(amount));
    assert_eq!(
        outcome.token_delta(&destination),
        i128::from(two.amount_out)
    );
    assert!(outcome.compute_units <= u64::from(route.compute_units));
}

/// **Each venue's row, written by the admin's `set_venue`, carries its
/// venue's legs through the `swap` program and pays the quotes**: a chain
/// of one or two recorded pools a venue, the mint that goes in being the
/// first pool's other side of what its next one takes, or the one named.
/// The venues whose instruction carries no minimum go alone here, as they
/// always do.
#[test]
fn a_row_written_by_the_admin_carries_its_venues_legs() {
    use dad_token::address::WRAPPED_SOL_MINT as SOL;
    const USDC: Address = Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
    const SSOL: Address = Address::from_str_const("sSo14endRuUbvQaJS3dq36Q829a3A6BEfoeeRGJywEh");
    const HNT: Address = Address::from_str_const("hntyVP6YFm1Hg25TN9WGLqM12b8TQmcknKrdu1oxWux");
    const XORCA: Address = Address::from_str_const("xorcaYqbXUNz3474ubUMJAdu2xgPsew3rUCe5ughT3N");
    const HASOL: Address = Address::from_str_const("haSo1Vz5aTsqEnz8nisfnEsipvbAAWpgzRDh2WhhMEh");
    const HYUSD: Address = Address::from_str_const("5YMkXAYccHSGnHn9nob9xEvv6Pvka9DZWH7nTbotTu9E");
    let perena = ("perena-usdc-usdg", &dad_venue_perena::MODULE as &dyn Venue);
    /// The mint between the legs (or paid out by the one leg), and what
    /// goes in.
    type Chain<'a> = (Address, u64, Vec<(&'a str, &'a dyn Venue)>);
    let chains: Vec<Chain<'_>> = vec![
        (
            USDC,
            1_000_000,
            vec![
                perena,
                ("stableswap-usdc-usdt", &dad_venue_stableswap::MODULE),
            ],
        ),
        (
            USDC,
            1_000_000,
            vec![perena, ("bankineco-usd-star", &dad_venue_bankineco::MODULE)],
        ),
        (
            USDC,
            1_000_000,
            vec![perena, ("jup-earn-usdc", &dad_venue_jup_earn::MODULE)],
        ),
        (
            USDC,
            5_000_000,
            vec![perena, ("huma-pst", &dad_venue_huma::MODULE)],
        ),
        (
            USDC,
            1_000_000,
            vec![perena, ("voltr-usdc", &dad_venue_voltr::MODULE)],
        ),
        (
            SOL,
            10_000_000,
            vec![
                ("sanctum-sols-swsol", &dad_venue_sanctum_sols::MODULE),
                ("stake-pool-free", &dad_venue_stake_pool::MODULE),
            ],
        ),
        (
            SOL,
            10_000_000,
            vec![
                ("sanctum-single-bybit", &dad_venue_sanctum_single::MODULE),
                (
                    "sanctum-multi-39-validators",
                    &dad_venue_sanctum_multi::MODULE,
                ),
            ],
        ),
        (
            SOL,
            10_000_000,
            vec![
                ("vault-liquid-jupsol", &dad_venue_vault_liquid::MODULE),
                ("stake-pool-fee-in", &dad_venue_stake_pool::MODULE),
            ],
        ),
        (
            SSOL,
            10_000_000,
            vec![
                ("solayer-sonic", &dad_venue_solayer::MODULE),
                ("solayer-bitget", &dad_venue_solayer::MODULE),
            ],
        ),
        (
            HNT,
            1_000_000_000,
            vec![("helium-mobile", &dad_venue_helium::MODULE)],
        ),
        (
            XORCA,
            1_000_000,
            vec![("xorca-vault", &dad_venue_xorca::MODULE)],
        ),
        (
            HASOL,
            10_000_000,
            vec![(
                "sanctum-infinity-hasol",
                &dad_venue_sanctum_infinity::MODULE,
            )],
        ),
        (
            HYUSD,
            1_000_000,
            vec![("hylo-exchange-usdc", &dad_venue_hylo_exchange::MODULE)],
        ),
    ];
    for (through, amount, legs) in chains {
        let what = legs[legs.len() - 1].0;
        // On the clock of the case recorded last.
        let (first, mut bench) = (legs.iter())
            .map(|(name, _)| case(name))
            .max_by_key(|(case, _)| case.slot)
            .unwrap();
        for (name, _) in &legs {
            let (other, _) = case(name);
            if other.slot != first.slot {
                add(&mut bench, &other, &first);
            }
        }
        add(&mut bench, &case("swap-deploy").0, &first);
        let mut deploy = deploy(&mut bench, &[]);
        let admin = dad_swap_admin::Deploy::at(deploy.program);
        let mut rows: Vec<&dyn Venue> = legs.iter().map(|(_, venue)| *venue).collect();
        rows.dedup_by_key(|venue| venue.info().id);
        for (slot, venue) in rows.into_iter().enumerate() {
            let row = venue.row().of(venue.info()).unwrap().encode();
            bench
                .send(&[admin.set_venue(bench.trader, slot as u8, &row)])
                .unwrap_or_else(|why| panic!("{what}: its row: {why:?}"));
        }
        deploy.config_data = bench.account(&deploy.config).unwrap().data;

        let pools: Vec<Arc<dyn Pool>> = legs
            .iter()
            .map(|(name, venue)| pool_of(&case(name).0, &bench, *venue))
            .collect();
        let given = pools[0].pair().other(&through).unwrap();
        let mut steps = vec![step(&bench, &*pools[0], given.mint, amount, Mode::ExactIn)];
        for pool in &pools[1..] {
            let fed = steps[steps.len() - 1].amount_out;
            steps.push(step(&bench, &**pool, through, fed, Mode::ExactIn));
        }
        let last = &steps[steps.len() - 1];
        let paid = pools[pools.len() - 1].pair().side(&last.output).unwrap();
        let trader = bench.trader;
        let source = bench
            .fund(&trader, &given.mint, &given.token_program, amount)
            .unwrap();
        let destination = dad_token::pda::ata(&trader, &paid.token_program, &paid.mint).unwrap();
        let held: Vec<&dyn Pool> = pools.iter().map(|pool| &**pool).collect();
        let route = built_on(
            &bench,
            first.rent_lamports_per_byte,
            &deploy,
            &held,
            &steps,
            Mode::ExactIn,
        )
        .unwrap_or_else(|why| panic!("{what}: {why:?}"));
        assert_eq!(route.form, Form::Route, "{what}");
        let outcome = bench
            .send(&route.instructions)
            .unwrap_or_else(|why| panic!("{what}: {why:?}"));
        assert_eq!(outcome.token_delta(&source), -i128::from(amount), "{what}");
        assert_eq!(
            outcome.token_delta(&destination),
            i128::from(last.amount_out),
            "{what}"
        );
        assert!(
            outcome.compute_units <= u64::from(route.compute_units),
            "{what}: {} of {}",
            outcome.compute_units,
            route.compute_units
        );
    }
}

/// **A sale pays into a wrapped SOL account made before rent was cut**,
/// on the two venues whose program syncs the account it pays: the route
/// syncs it first. The same route without that is refused, the account's
/// reserve changed by the leg; an account the route makes is not synced.
#[test]
fn a_sale_pays_into_an_account_that_records_an_old_reserve() {
    let sales: [(&str, &dyn Venue); 2] = [
        ("sanctum-sols-swsol", &dad_venue_sanctum_sols::MODULE),
        ("vault-liquid-jupsol", &dad_venue_vault_liquid::MODULE),
    ];
    let changed = SwapError::UserAccountIdentityChanged.code();
    for (name, venue) in sales {
        let (held, mut bench) = case(name);
        add(&mut bench, &case("swap-deploy").0, &held);
        let deploy = deploy(&mut bench, &[venue]);
        let pool = pool_of(&held, &bench, venue);
        let given = pool.pair().other(&WRAPPED_SOL_MINT).unwrap();
        let (trader, token) = (bench.trader, dad_token::address::TOKEN_PROGRAM);
        let amount = 10_000_000;
        bench
            .fund(&trader, &given.mint, &given.token_program, amount)
            .unwrap();
        let sale = step(&bench, &*pool, given.mint, amount, Mode::ExactIn);
        let paid = dad_token::pda::ata(&trader, &token, &WRAPPED_SOL_MINT).unwrap();
        let sync = dad_tx::ix::sync_native(&token, &paid);
        for reserve in [None, Some(2_039_280), Some(1_488_440)] {
            let what = format!("{name}: {reserve:?}");
            let mut bench = bench.clone();
            if let Some(reserve) = reserve {
                bench.fund(&trader, &WRAPPED_SOL_MINT, &token, 5).unwrap();
                bench.made_at_reserve(&paid, reserve);
            }
            let route = built_on(
                &bench,
                held.rent_lamports_per_byte,
                &deploy,
                &[&*pool],
                &[sale],
                Mode::ExactIn,
            )
            .unwrap();
            assert_eq!(route.form, Form::Route, "{what}");
            let syncs = route.instructions.iter().filter(|ix| **ix == sync).count();
            assert_eq!(syncs, usize::from(reserve.is_some()), "{what}");
            // The program holds the route to its floor, which is the quote.
            let outcome = bench.clone().send(&route.instructions).unwrap();
            assert!(
                outcome.compute_units <= u64::from(route.compute_units),
                "{what}"
            );
            if reserve.is_some() {
                let without: Vec<_> = (route.instructions.iter())
                    .filter(|ix| **ix != sync)
                    .cloned()
                    .collect();
                let why = bench.send(&without).unwrap_err();
                assert!(
                    is_the_venues(&why, &deploy.program, changed),
                    "{what}: {why}"
                );
            }
        }
    }
}

/// **A split as built runs, and pays its two quotes to the atom**: SOL to
/// USDC, three fifths on the DLMM pool and two on a Raydium CPMM pool
/// (recorded on its own and put on the same bench), built as one
/// transaction of two `swap` instructions. The trader receives the two
/// routes' quotes together, to the atom; the transaction burns under the
/// compute it declares; only the payer signs; the wrapped SOL both routes
/// were fed from
/// is wrapped once and closed. The second route asked one atom over what
/// its pool pays is refused in the second instruction, at its floor.
#[test]
fn a_split_as_built_pays_its_two_quotes() {
    let mut r = route();
    let (cpmm_case, _) = case("raydium-cpmm-sol-usdc");
    let (dlmm_case, _) = case("meteora-dlmm-sol-usdc");
    add(&mut r.bench, &cpmm_case, &dlmm_case);
    let cpmm = pool_of(&cpmm_case, &r.bench, &dad_venue_raydium_cpmm::MODULE);
    assert!(cpmm.pair().side(&r.usdc).is_some());
    let venues: [&dyn Venue; 2] = [
        &dad_venue_meteora_dlmm::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
    ];
    let deploy = deploy(&mut r.bench, &venues);
    let sol = 1_000_000_000;
    let a = step(
        &r.bench,
        &*r.dlmm,
        WRAPPED_SOL_MINT,
        sol * 3 / 5,
        Mode::ExactIn,
    );
    let b = step(
        &r.bench,
        &*cpmm,
        WRAPPED_SOL_MINT,
        sol * 2 / 5,
        Mode::ExactIn,
    );
    let split = |second: Step| -> Result<Built, Declined> {
        let chain = r.bench.chain();
        let facts = ReadNow(r.bench.chain());
        let clock = r.bench.clock();
        let steps = [a, second];
        let first = [PlannedStep {
            pool: &*r.dlmm,
            accounts: &chain,
            step: &steps[0],
        }];
        let other = [PlannedStep {
            pool: &*cpmm,
            accounts: &chain,
            step: &steps[1],
        }];
        let routes = [
            Planned {
                steps: &first,
                share_bps: 6_000,
            },
            Planned {
                steps: &other,
                share_bps: 4_000,
            },
        ];
        build(
            &routes,
            &Request {
                trader: r.bench.trader,
                recipient: r.bench.trader,
                payer: r.bench.payer,
                mode: Mode::ExactIn,
                slippage_bps: 0,
                min_profit: None,
                fee: None,
                tip: None,
                priority: Priority::None,
                wrap_sol: true,
                version: Version::V0,
                deploy: &deploy,
                images: &[],
                blockhash: None,
                wallet: &facts,
                clock: &clock,
                rent: r.rent,
            },
            &mut BuildScratch::new(),
        )
    };
    let built = split(b).unwrap();
    assert_eq!(
        (built.form, built.shape, built.swaps.len()),
        (Form::Route, BuildShape::TokenExactInSplit, 2)
    );
    assert_eq!(built.amount_out, a.amount_out + b.amount_out);
    let wrapped = dad_token::pda::ata(
        &r.bench.trader,
        &dad_token::address::TOKEN_PROGRAM,
        &WRAPPED_SOL_MINT,
    )
    .unwrap();
    let wraps = built
        .instructions
        .iter()
        .filter(|ix| ix.program_id == dad_token::address::SYSTEM_PROGRAM)
        .count();
    assert_eq!(wraps, 1, "one wrap for both routes");
    let mut bench = r.bench.clone();
    let outcome = bench.send(&built.instructions).unwrap();
    let usdc_program = r.dlmm.pair().side(&r.usdc).unwrap().token_program;
    assert_eq!(
        gained(&r, &outcome, &r.usdc, &usdc_program),
        i128::from(a.amount_out + b.amount_out)
    );
    assert!(
        outcome.compute_units <= u64::from(built.compute_units),
        "burnt {}, declared {}",
        outcome.compute_units,
        built.compute_units
    );
    assert_eq!(outcome.signers, [r.bench.payer]);
    assert!(bench.account(&wrapped).is_none());
    // The second route one atom over what its pool pays: refused in the
    // second instruction, by the CPMM program at the minimum the build
    // wrote into its instruction (its row admits the floor there).
    let greedy = split(Step {
        amount_out: b.amount_out + 1,
        ..b
    })
    .unwrap();
    let mut bench = r.bench.clone();
    let refused = bench.send(&greedy.instructions).unwrap_err();
    let second = usize::from(greedy.swaps[1]);
    assert!(
        refused.starts_with(&format!("InstructionError({second}, "))
            && refused.contains(&format!("Program {} failed", cpmm.info().program)),
        "{refused}"
    );
}

/// The least SOL the DLMM pool walks each number of bins for, from one
/// to `most`, found by steps of 5 % from 10 SOL: `[turns - 1]`.
fn least_for_turns(r: &Route, most: u16) -> Vec<u64> {
    let turns = |amount: u64| {
        quote(
            &r.bench,
            &*r.dlmm,
            &WRAPPED_SOL_MINT,
            amount,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap()
        .walk_steps
        .unwrap()
    };
    let mut least = Vec::new();
    let mut amount = 10_000_000_000u64;
    while least.len() < usize::from(most) {
        if turns(amount) > least.len() as u16 {
            least.push(amount);
        }
        amount = amount * 105 / 100;
    }
    least
}

/// **A walking leg fed past its quote's turns runs on the limit's margin,
/// and only so far** (measured): on the DLMM pool of SOL against USDC a
/// bin walked burns about 5,200 units, which the leg declares at 6,100 a
/// bin and the limit a fifth over everything. A route of one step whose
/// step says it walks one bin, fed what walks seven, runs and pays what
/// the pool pays for it; fed what walks eight, it runs out of compute.
/// The margin is no rule for a leg fed past its quote: an exact-out chain,
/// which feeds its legs up to twice their quote, is declared from what
/// its legs walk fed that (the next proof).
#[test]
fn a_walking_leg_fed_past_its_quotes_turns_runs_out_past_the_margin() {
    let mut r = route();
    let venues: [&dyn Venue; 2] = [&dad_venue_meteora_dlmm::MODULE, &dad_venue_pumpswap::MODULE];
    let deploy = deploy(&mut r.bench, &venues);
    let least = least_for_turns(&r, 8);
    let usdc_program = r.dlmm.pair().side(&r.usdc).unwrap().token_program;
    let fed = |turns: usize| {
        let at = step(
            &r.bench,
            &*r.dlmm,
            WRAPPED_SOL_MINT,
            least[turns - 1],
            Mode::ExactIn,
        );
        assert_eq!(at.walk_steps, Some(turns as u16));
        let said_one = Step {
            walk_steps: Some(1),
            ..at
        };
        let built = built(&r, &deploy, &[&*r.dlmm], &[said_one], Mode::ExactIn).unwrap();
        let mut bench = r.bench.clone();
        (at, built.compute_units, bench.send(&built.instructions))
    };
    let (seven, limit, ran) = fed(7);
    let ran = ran.unwrap();
    assert!(ran.compute_units <= u64::from(limit));
    assert_eq!(
        gained(&r, &ran, &r.usdc, &usdc_program),
        i128::from(seven.amount_out)
    );
    let (_, _, out) = fed(8);
    let why = out.unwrap_err();
    assert!(
        why.contains("exceeded CUs meter") || why.contains("ComputationalBudgetExceeded"),
        "{why}"
    );
}

/// **A pool whose venue does not pin its output**: an exact-out route
/// through it is the chain fed its cap.
struct NoPin(Arc<dyn Pool>, &'static dad_venue::Info);

impl NoPin {
    fn of(pool: Arc<dyn Pool>) -> NoPin {
        let info = dad_venue::Info {
            pins_output: dad_venue::PinsOutput {
                buy: false,
                sell: false,
            },
            ..*pool.info()
        };
        NoPin(pool, Box::leak(Box::new(info)))
    }
}

impl Pool for NoPin {
    fn info(&self) -> &'static dad_venue::Info {
        self.1
    }
    fn key(&self) -> Address {
        self.0.key()
    }
    fn pair(&self) -> dad_venue::Pair {
        self.0.pair()
    }
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.0.reads(input, walk, accounts)
    }
    fn quote(&self, q: &dad_venue::Query<'_>) -> Result<dad_venue::Quoted, dad_venue::Refusal> {
        self.0.quote(q)
    }
    fn at_spot(&self, q: &dad_venue::Query<'_>) -> Result<u64, dad_venue::Refusal> {
        self.0.at_spot(q)
    }
    fn leg(
        &self,
        req: &dad_venue::LegReq,
        accounts: &dyn Accounts,
        clock: &dad_venue::Clock,
    ) -> Result<dad_venue::Leg, dad_venue::Decline> {
        self.0.leg(req, accounts, clock)
    }
}

/// **An exact-out chain fed twice its quote is declared from the bins it
/// walks fed that**: one step on the DLMM pool, its venue taken as one
/// that pins nothing, asked the USDC that twelve bins' worth of SOL buys
/// at a slippage of 10,000 basis points, is fed twice that SOL and walks
/// twenty-five bins. The build asks the pool again at the cap and
/// declares the leg from those bins: the route runs under its limit and
/// the trader receives what the pool pays for the cap. Declared from its
/// quote's twelve, it runs out of compute.
#[test]
fn an_exact_out_chain_fed_twice_its_quote_runs_under_its_limit() {
    let mut r = route();
    let venues: [&dyn Venue; 2] = [&dad_venue_meteora_dlmm::MODULE, &dad_venue_pumpswap::MODULE];
    let deploy = deploy(&mut r.bench, &venues);
    let least = least_for_turns(&r, 12);
    let pool = NoPin::of(Arc::clone(&r.dlmm));
    let sol = least[11];
    let at = step(&r.bench, &pool, WRAPPED_SOL_MINT, sol, Mode::ExactIn);
    assert_eq!(at.walk_steps, Some(12));
    let cap = max_in(sol, 10_000);
    let at_cap = quote(
        &r.bench,
        &pool,
        &WRAPPED_SOL_MINT,
        cap,
        Mode::ExactIn,
        Walk::WIDEST,
    )
    .unwrap();
    assert_eq!(at_cap.walk_steps, Some(25));
    let chain = r.bench.chain();
    let facts = ReadNow(r.bench.chain());
    let clock = r.bench.clock();
    let planned = [PlannedStep {
        pool: &pool,
        accounts: &chain,
        step: &at,
    }];
    let req = Request {
        trader: r.bench.trader,
        recipient: r.bench.trader,
        payer: r.bench.payer,
        mode: Mode::ExactOut,
        slippage_bps: 10_000,
        min_profit: None,
        fee: None,
        tip: None,
        priority: Priority::None,
        wrap_sol: true,
        version: Version::V0,
        deploy: &deploy,
        images: &[],
        blockhash: None,
        wallet: &facts,
        clock: &clock,
        rent: r.rent,
    };
    let built = build(
        &[Planned {
            steps: &planned,
            share_bps: 10_000,
        }],
        &req,
        &mut BuildScratch::new(),
    )
    .unwrap();
    assert!(built.spends_threshold);
    assert_eq!(built.max_amount_in, cap);
    let mut bench = r.bench.clone();
    let outcome = bench.send(&built.instructions).unwrap();
    assert!(
        outcome.compute_units <= u64::from(built.compute_units),
        "burnt {}, declared {}",
        outcome.compute_units,
        built.compute_units
    );
    let usdc_program = r.dlmm.pair().side(&r.usdc).unwrap().token_program;
    assert_eq!(
        gained(&r, &outcome, &r.usdc, &usdc_program),
        i128::from(at_cap.amount)
    );
}
