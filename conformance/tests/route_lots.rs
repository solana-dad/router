//! **A venue that counts in lots, through the `swap` program** (SPEC §4.5,
//! `PS_DIV`).
//!
//! Archer's program reads its input and its least output in lots. A route
//! writes atoms where a leg names them; with `PS_DIV` the program writes
//! the running amount over the input's lot, rounded down, and the leg's
//! floor over the output's lot, rounded up. On the recorded Archer SOL/USDC
//! market, beside Raydium CPMM's pool (whose one-step route through the
//! program is the template: its config, guard, claims, wrap and closes),
//! the route's step is Archer's own leg with those two patches. Each way,
//! with an input that is not a whole number of lots, the transaction lands
//! on the real programs: Archer takes the whole lots and pays its module's
//! quote of them to the atom, the leftover under one lot stays with the
//! trader (the source claim allows it), and Archer's own minimum, in lots,
//! is the floor's.

use std::sync::Arc;

use dad_conformance::route::{chain, step, with_loaded_limit, Ask, Market};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{AccountMeta, Instruction, LegReq, Mode, Pool, Venue, Walk};
use dad_wire::encode::{StepSpec, SwapBuilder};
use dad_wire::event::EventView;
use dad_wire::wire::{AcctMeta, Patch, StepKind};
use dad_wire::SwapView;

fn place(accounts: &mut Vec<AccountMeta>, meta: &AccountMeta) -> u8 {
    match accounts.iter().position(|m| m.pubkey == meta.pubkey) {
        Some(p) => {
            accounts[p].is_writable |= meta.is_writable;
            accounts[p].is_signer |= meta.is_signer;
            p as u8
        }
        None => {
            accounts.push(meta.clone());
            (accounts.len() - 1) as u8
        }
    }
}

#[test]
fn a_lot_venue_takes_its_input_and_floor_in_lots_through_the_swap_program() {
    let archer: &'static dyn Venue = &dad_venue_archer::MODULE;
    let cpmm: &'static dyn Venue = &dad_venue_raydium_cpmm::MODULE;
    let mut market = Market::of(&["archer-sol-usdc", "raydium-cpmm-sol-usdc"]);
    let deploy = market.deploy(&[archer, cpmm]);
    let a: Arc<dyn Pool> = market.pool(archer);
    let c: Arc<dyn Pool> = market.pool(cpmm);
    let usdc = a.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let (usdc_mint, usdc_program) = (usdc.mint, usdc.token_program);
    let trader = market.bench.trader;
    market
        .bench
        .fund(&trader, &usdc_mint, &usdc_program, 1_000_000_000_000)
        .unwrap();
    let book =
        dad_venue_archer::accounts::Market::decode(&market.bench.account(&a.key()).unwrap().data)
            .unwrap();
    let mut landed = 0;
    for (input, amount) in [
        (
            WRAPPED_SOL_MINT,
            1_000_000_000 + book.base_atoms_per_base_lot / 2 + 7,
        ),
        (
            usdc_mint,
            150_000_000 + book.quote_atoms_per_quote_lot / 2 + 3,
        ),
    ] {
        let base_in = input == book.base_mint;
        let (in_lot, out_lot) = if base_in {
            (book.base_atoms_per_base_lot, book.quote_atoms_per_quote_lot)
        } else {
            (book.quote_atoms_per_quote_lot, book.base_atoms_per_base_lot)
        };
        let what = format!("{amount} of {input}, lots {in_lot}/{out_lot}");
        // Each way divides: the input where its lot is more than an atom,
        // the floor where the output's is.
        assert!(in_lot > 1 || out_lot > 1, "{what}");
        let output = a.pair().other(&input).unwrap().mint;
        // The template: CPMM's one-step route through the program.
        let bench = &market.bench;
        let cp: &dyn Pool = &*c;
        let one = [(cp, chain(bench, &[cp], input, amount)[0])];
        let ask = Ask {
            slippage_bps: 50,
            ..Ask::EXACT_IN
        };
        let template = market
            .build(&deploy, &[(&one, 10_000)], &ask, &bench.chain())
            .unwrap_or_else(|why| panic!("{what}: template: {why}"));
        let at = usize::from(template.swaps[0]);
        let swap_ix = &template.instructions[at];
        let view = SwapView::parse(&swap_ix.data, swap_ix.accounts.len()).unwrap();
        let mut b = SwapBuilder::from_view(&view);
        let cpmm_step = b.steps[0].clone();
        // Archer's quote and leg, at the bench's state.
        let quoted = step(bench, &*a, input, amount, Mode::ExactIn);
        let leg = a
            .leg(
                &LegReq {
                    trader,
                    recipient: trader,
                    payer: market.bench.payer,
                    input,
                    output,
                    amount_in: amount,
                    amount_out: quoted.amount_out,
                    slippage_bps: 50,
                    mode: Mode::ExactIn,
                    walk_steps: quoted.walk_steps,
                    walk: Walk::WIDEST,
                },
                &bench.chain(),
                &bench.clock(),
            )
            .unwrap_or_else(|why| panic!("{what}: leg: {why:?}"));
        let mut accounts = swap_ix.accounts.clone();
        let program_ix = place(
            &mut accounts,
            &AccountMeta::new_readonly(leg.swap.program_id, false),
        );
        let metas: Vec<AcctMeta> = leg
            .swap
            .accounts
            .iter()
            .map(|m| AcctMeta::new(place(&mut accounts, m), m.is_writable, m.is_signer))
            .collect();
        let src = place(&mut accounts, &AccountMeta::new(leg.source, false));
        let dst = place(&mut accounts, &AccountMeta::new(leg.destination, false));
        assert_eq!((src, dst), (cpmm_step.src_ix, cpmm_step.dst_ix), "{what}");
        let data = leg.swap.data.clone();
        let mut archer_step = StepSpec::venue(0, src, dst, program_ix, &metas, &data);
        archer_step.rate_amounts(quoted.amount_out, amount).unwrap();
        archer_step
            .patch_from_data(
                Patch::running_in(dad_venue_archer::trade::AMOUNT_IN_AT, 0).div(in_lot),
            )
            .patch_from_data(
                Patch::hop_min_out(dad_venue_archer::trade::MIN_OUT_AT, 0).div(out_lot),
            );
        b.steps = vec![archer_step];
        // The source may keep what is under one lot of the input, and what
        // one lot of the output costs (a venue buys whole lots of it); the
        // floor is the leg's.
        let min_out = dad_venue::min_out(quoted.amount_out, 50);
        let out_lot_cost = (u128::from(amount) * u128::from(out_lot))
            .div_ceil(u128::from(quoted.amount_out)) as u64;
        let dust = in_lot - 1 + out_lot_cost;
        for claim in &mut b.claims {
            if claim.acct_ix == src && claim.lo < 0 {
                claim.hi = claim.lo + i64::try_from(dust).unwrap();
            }
            if claim.acct_ix == dst && claim.lo > 0 {
                claim.lo = i64::try_from(min_out).unwrap();
            }
        }
        let data = b
            .try_build(accounts.len())
            .unwrap_or_else(|why| panic!("{what}: {why:?}"));
        let mut instructions = template.instructions.clone();
        instructions[at] = Instruction {
            program_id: swap_ix.program_id,
            accounts,
            data,
        };
        // Archer's compute and books on top of the template's budget.
        let limit = template.compute_units + leg.compute_units;
        if let Some(cu) = instructions.iter_mut().find(|ix| {
            ix.program_id == dad_token::address::COMPUTE_BUDGET_PROGRAM
                && ix.data.first() == Some(&2)
        }) {
            cu.data[1..5].copy_from_slice(&limit.to_le_bytes());
        }
        let sent = with_loaded_limit(&instructions, 64 * 1024 * 1024);
        let mut bench = market.bench.clone();
        let ran = bench
            .send(&sent)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        let ev = ran
            .logs
            .iter()
            .filter_map(|l| l.strip_prefix("Program data: "))
            .flat_map(|f| f.split(' '))
            .filter_map(dad_conformance::rpc::unbase64)
            .find_map(|bytes| EventView::parse(&bytes).map(|v| v.steps().collect::<Vec<_>>()))
            .expect("the swap program's event");
        let lots_in = amount / in_lot;
        // Archer took whole lots and paid its module's quote of them.
        let whole = lots_in * in_lot;
        let module = step(&market.bench, &*a, input, whole, Mode::ExactIn).amount_out;
        assert!(
            ev[0].actual_in <= whole && ev[0].actual_in + dust >= amount,
            "{what}: took {}",
            ev[0].actual_in
        );
        assert_eq!(
            ev[0].actual_out, module,
            "{what}: pays its module's quote of the whole lots"
        );
        assert!(ev[0].actual_out >= min_out, "{what}");
        // The floor the venue was handed, in lots, is the leg's rounded up.
        let floor_lots = min_out.div_ceil(out_lot);
        assert!(floor_lots * out_lot >= min_out, "{what}");
        assert!(matches!(
            view.steps().next().unwrap().kind,
            StepKind::Venue { .. }
        ));
        println!(
            "{what}: took {} ({} lots), paid {} (module {module}), floor {min_out}, burnt {}",
            ev[0].actual_in, lots_in, ev[0].actual_out, ran.compute_units
        );
        landed += 1;
    }
    assert_eq!(landed, 2);
}
