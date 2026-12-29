//! **The `swap` program's config on the bench is made in the test, of
//! public rows only.**
//!
//! A route runs on the `swap` program only through a venue its config
//! has a row for. The config every route proof runs on is written by
//! `route::deploy` from the rows the public modules declare
//! ([`dad_venue::Venue::row`]), with parameters of a deploy's own: no
//! config is read from a chain, and no case holds one. `route::rows_are_public`
//! holds a config to that, row by row, to the byte.

use dad_assembler::Form;
use dad_conformance::case::cases;
use dad_conformance::proof::{cases_dir, programs_dir, sealed};
use dad_conformance::route::{
    chain, land, public, routes_dir, rows_are_public, Ask, Market, SWAP_CASE,
};
use dad_conformance::Case;
use dad_search::route::Step;
use dad_swap_admin::{differences, held_row, next_slot, row, slot_of, Deploy};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{AccountMeta, Instruction};
use dad_venue::{Address, Pool, Venue};
use dad_wire::admin::{encode_set_params, encode_tombstone_venue, Params};
use dad_wire::config::{
    ConfigMut, ConfigView, CANONICAL_T22_DENIED, OFF_FLAGS, ROW_LEN, ROW_VENUE_ID,
};
use dad_wire::consts::{CFG_FEE_PINNED, CFG_IX_GUARD_OFF, CFG_PAUSED, PROGRAM_ID};
use dad_wire::SwapError;

/// **A module's row, rehearsed on a deploy of its own**: the same
/// executable at a second address, its config made by `INIT_CONFIG`, a
/// row already in it, and the module's row as the admin tool writes it
/// from the module, added with `SET_VENUE` at `n_slots`. The row read
/// back is the module's to the byte, and a route through that slot lands
/// on that deploy. The reference deploy's config is left as it was.
#[test]
fn a_modules_row_rehearsed_on_its_own_deploy_carries_a_route() {
    rehearse_row(
        &dad_venue_raydium_cpmm::MODULE,
        "raydium-cpmm-sol-usdc",
        true,
    );
}

/// The classic pools' rows are accepted by the real swap program and a
/// route through each newly written row lands on that same deploy.
#[test]
fn a_classic_amm_row_rehearsed_on_its_own_deploy_carries_a_route() {
    let venues: [(&dyn Venue, &str); 9] = [
        (&dad_venue_orca_v1::MODULE, "orca-v1-sol-usdc"),
        (&dad_venue_orca_v2::MODULE, "orca-v2-sol-usdc"),
        (&dad_venue_token_swap::MODULE, "token-swap-sol-usdt"),
        (&dad_venue_penguin::MODULE, "penguin-sol-usdc"),
        (&dad_venue_saros::MODULE, "saros-sol-usdc"),
        (&dad_venue_dexlab::MODULE, "dexlab-sol-usdc"),
        (&dad_venue_stepn::MODULE, "stepn-sol-usdc"),
        (&dad_venue_bonkswap::MODULE, "bonkswap-bonk-sol"),
        (&dad_venue_guacswap::MODULE, "guacswap-sol-usdc"),
    ];
    for (venue, case) in venues {
        rehearse_row(venue, case, false);
    }
}

/// The recorded swap program accepts the lending pair's row as written.
#[test]
fn an_omnipair_row_rehearsed_on_its_own_deploy_carries_a_route() {
    rehearse_row(&dad_venue_omnipair::MODULE, "omnipair-sol-usdc", true);
}

/// The recorded swap program accepts Stabble CLMM's row as written.
#[test]
fn a_stabble_clmm_row_rehearsed_on_its_own_deploy_carries_a_route() {
    rehearse_row(
        &dad_venue_stabble_clmm::MODULE,
        "stabble-clmm-sol-usdc",
        false,
    );
}

/// The recorded swap program accepts Saros DLMM's row as written.
#[test]
fn a_saros_dlmm_row_rehearsed_on_its_own_deploy_carries_a_route() {
    rehearse_row(&dad_venue_saros_dlmm::MODULE, "saros-dlmm-usdc-usdt", false);
}

/// The recorded swap program accepts Crema's row as written.
#[test]
fn a_crema_row_rehearsed_on_its_own_deploy_carries_a_route() {
    rehearse_row(&dad_venue_crema::MODULE, "crema-sol-usdc", true);
}

/// The recorded swap program accepts Aldrin's row as written.
#[test]
fn an_aldrin_row_rehearsed_on_its_own_deploy_carries_a_route() {
    rehearse_row(&dad_venue_aldrin::MODULE, "aldrin-sol-usdc", false);
}

/// The recorded swap program accepts Scale AMM's row as written.
#[test]
fn a_scale_amm_row_rehearsed_on_its_own_deploy_carries_a_route() {
    rehearse_row(&dad_venue_scale_amm::MODULE, "scale-amm-sol", true);
}

fn rehearse_row(venue: &dyn Venue, case: &str, from_sol: bool) {
    let mut market = Market::of(&[case]);
    let reference = market.deploy(&[]);
    let (deploy, admin) = own_deploy(&mut market, &reference);
    let bench = &mut market.bench;
    let params = Params {
        fee_authority: [0; 32],
        max_fee_bps: 0,
        max_slack_bps: 100,
        flags: 0,
        t22_denied_ext: CANONICAL_T22_DENIED,
    };
    bench
        .send(&[deploy.init_config(admin, &params).unwrap()])
        .unwrap();
    // A row already there: the module's goes after it.
    let first = &dad_venue_pumpswap::MODULE;
    let config = |bench: &dad_conformance::Bench| bench.account(&deploy.config).unwrap().data;
    assert_eq!(next_slot(&config(bench)), Ok(0));
    bench
        .send(&[deploy.set_venue(admin, 0, &row(first).unwrap())])
        .unwrap();

    let ours = row(venue).unwrap();
    let slot = next_slot(&config(bench)).unwrap();
    assert_eq!(slot, 1);
    bench.send(&[deploy.set_venue(admin, slot, &ours)]).unwrap();

    let written = bench.account(&deploy.config).unwrap();
    assert_eq!(written.owner, deploy.program);
    let view = ConfigView::new(&written.data).unwrap();
    assert_eq!(view.admin(), admin.as_array());
    assert_eq!(view.n_slots(), 2);
    assert_eq!(view.max_fee_bps(), 0);
    let held = held_row(&written.data, usize::from(slot)).unwrap();
    assert_eq!(differences(&ours, &held), []);
    assert_eq!(
        slot_of(&written.data, &venue.info().program),
        Some(usize::from(slot))
    );
    assert_eq!(
        rows_are_public(&written.data).unwrap(),
        [first.info().id, venue.info().id]
    );
    assert_eq!(
        bench.account(&reference.config).unwrap().data,
        reference.config_data
    );

    // A route through that slot, sent to this deploy.
    let on_it = dad_assembler::Deploy {
        program: deploy.program,
        config: deploy.config,
        config_data: written.data,
        program_bytes: reference.program_bytes,
    };
    let pool = market.pool(venue);
    let (input, amount) = if from_sol {
        (WRAPPED_SOL_MINT, 100_000_000)
    } else {
        let side = pool.pair().quote;
        let trader = market.bench.trader;
        market
            .bench
            .fund(&trader, &side.mint, &side.token_program, 1_000_000)
            .unwrap();
        (side.mint, 1_000_000)
    };
    let steps = chain(&market.bench, &[&*pool], input, amount);
    let route: Vec<(&dyn Pool, Step)> = vec![(&*pool, steps[0])];
    let built = market
        .build(
            &on_it,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &market.bench.chain(),
        )
        .unwrap();
    assert_eq!(built.form, Form::Route, "{case}");
    let swap = &built.instructions[usize::from(built.swaps[0])];
    assert_eq!(swap.program_id, deploy.program);
    assert!(swap
        .accounts
        .iter()
        .any(|meta| meta.pubkey == deploy.config));
    land(&market, &built, &built.instructions).unwrap_or_else(|why| panic!("{case}: {why}"));
}

/// **A venue's row added to a config carries a two-hop route**: the row is
/// written on the recorded executable by the admin's instruction, in the
/// next slot of a config that holds another venue's, and a route of two
/// steps through both is paid the quote of its last. Gavel's, its pool of
/// SOL second; and OpenBook V2's, whose book takes USDC in whole lots.
#[test]
fn a_row_added_to_the_config_carries_a_two_hop_route() {
    for (case, venue, middle, amount) in [
        (
            "gavel-deep",
            &dad_venue_gavel::MODULE as &'static dyn Venue,
            WRAPPED_SOL_MINT,
            100_000_000,
        ),
        (
            "openbook-v2-deep",
            &dad_venue_openbook_v2::MODULE,
            Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
            100_000_000,
        ),
    ] {
        let mut market = Market::of(&[case, "raydium-cpmm-sol-usdc"]);
        let cpmm = &dad_venue_raydium_cpmm::MODULE;
        let reference = market.deploy(&[]);
        let (deploy, admin) = own_deploy(&mut market, &reference);
        let params = Params {
            fee_authority: [0; 32],
            max_fee_bps: 0,
            max_slack_bps: 100,
            flags: 0,
            t22_denied_ext: CANONICAL_T22_DENIED,
        };
        market
            .bench
            .send(&[deploy.init_config(admin, &params).unwrap()])
            .unwrap();
        market
            .bench
            .send(&[deploy.set_venue(admin, 0, &row(cpmm).unwrap())])
            .unwrap();
        let data = market.bench.account(&deploy.config).unwrap().data;
        let slot = next_slot(&data).unwrap();
        assert_eq!(slot, 1);
        let ours = row(venue).unwrap();
        market
            .bench
            .send(&[deploy.set_venue(admin, slot, &ours)])
            .unwrap();
        let written = market.bench.account(&deploy.config).unwrap().data;
        assert_eq!(held_row(&written, usize::from(slot)).unwrap(), ours);
        assert_eq!(next_slot(&written), Ok(2));
        let on_it = dad_assembler::Deploy {
            program: deploy.program,
            config: deploy.config,
            config_data: written,
            program_bytes: reference.program_bytes,
        };
        let first = market.pool(cpmm);
        let second = market.pool(venue);
        let input = first.pair().other(&middle).unwrap();
        let trader = market.bench.trader;
        market
            .bench
            .fund(&trader, &input.mint, &input.token_program, amount)
            .unwrap();
        let steps = chain(&market.bench, &[&*first, &*second], input.mint, amount);
        let route = [(&*first, steps[0]), (&*second, steps[1])];
        let built = market
            .build(
                &on_it,
                &[(&route, 10_000)],
                &Ask::EXACT_IN,
                &market.bench.chain(),
            )
            .unwrap();
        assert_eq!(built.form, Form::Route);
        let landed = land(&market, &built, &built.instructions).unwrap();
        let out = second.pair().other(&middle).unwrap();
        let account =
            dad_token::pda::ata(&market.bench.trader, &out.token_program, &out.mint).unwrap();
        assert_eq!(
            landed.outcome.token_delta(&account),
            i128::from(steps[1].amount_out)
        );
    }
}

/// A venue's row is written by the admin before its pools can be called
/// through the swap program. Exercise each venue's sale, which pins its
/// input, against both real executables on a local deploy. A
/// Boop.fun sale pays out of a System account, which the swap program
/// holds never to go down: with its row written it is still sent alone.
/// Rise is run as `live-cases/` holds it, on the build it runs now: the
/// bytes declared are held to the byte, and the module declares that one's.
#[test]
fn a_venues_row_carries_its_sale() {
    let cases: [(&str, &dyn Venue); 8] = [
        ("boop-fun-deep", &dad_venue_boop_fun::MODULE),
        ("memefun-tapered", &dad_venue_memefun::MODULE),
        ("trends-deep", &dad_venue_trends::MODULE),
        ("virtuals-deep", &dad_venue_virtuals::MODULE),
        ("metadao-deep", &dad_venue_metadao::MODULE),
        ("sendfun-amm-deep", &dad_venue_sendfun_amm::MODULE),
        (
            "sendfun-launchpad-deep",
            &dad_venue_sendfun_launchpad::MODULE,
        ),
        ("rise-deep", &dad_venue_rise::MODULE),
    ];
    for (name, venue) in cases {
        let mut market = if name == "rise-deep" {
            let live = sealed("live-cases", include_str!("../live-evidence.txt"), name);
            let swap = Case::load(&cases_dir().join(SWAP_CASE)).unwrap();
            let live = live.into_iter().map(|(name, case, _)| (name, case));
            Market::on(live.chain([(SWAP_CASE.to_string(), swap)]).collect())
        } else {
            Market::of(&[name])
        };
        let reference = market.deploy(&[]);
        let (deploy, admin) = own_deploy(&mut market, &reference);
        let params = Params {
            fee_authority: [0; 32],
            max_fee_bps: 0,
            max_slack_bps: 10_000,
            flags: 0,
            t22_denied_ext: CANONICAL_T22_DENIED,
        };
        let bench = &mut market.bench;
        bench
            .send(&[deploy.init_config(admin, &params).unwrap()])
            .unwrap();
        let ours = row(venue).unwrap();
        let slot = next_slot(&bench.account(&deploy.config).unwrap().data).unwrap();
        bench.send(&[deploy.set_venue(admin, slot, &ours)]).unwrap();
        let written = bench.account(&deploy.config).unwrap();
        assert_eq!(held_row(&written.data, usize::from(slot)), Some(ours));
        let on_it = dad_assembler::Deploy {
            program: deploy.program,
            config: deploy.config,
            config_data: written.data,
            program_bytes: reference.program_bytes,
        };
        let pool = market.pool(venue);
        let pair = pool.pair();
        let trader = market.bench.trader;
        let amount = 1_000_000_000_000;
        let source = market
            .bench
            .fund(&trader, &pair.base.mint, &pair.base.token_program, amount)
            .unwrap();
        let steps = chain(&market.bench, &[&*pool], pair.base.mint, amount);
        let route: Vec<(&dyn Pool, Step)> = vec![(&*pool, steps[0])];
        let built = market
            .build(
                &on_it,
                &[(&route, 10_000)],
                &Ask::EXACT_IN,
                &market.bench.chain(),
            )
            .unwrap_or_else(|why| panic!("{name}: {why:?}"));
        let alone = pool.debits_a_system_account(&pair.base.mint);
        assert_eq!(alone, name.starts_with("boop-fun"), "{name}");
        let form = if alone { Form::Direct } else { Form::Route };
        assert_eq!(built.form, form, "{name}");
        let landed = land(&market, &built, &built.instructions)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let outcome = landed.outcome;
        assert_eq!(outcome.token_delta(&source), -i128::from(amount), "{name}");
        let gained = if pair.quote.mint == WRAPPED_SOL_MINT {
            outcome.lamport_delta(&trader) + i128::from(outcome.fee)
        } else {
            let dest =
                dad_token::pda::ata(&trader, &pair.quote.token_program, &pair.quote.mint).unwrap();
            outcome.token_delta(&dest)
        };
        assert_eq!(gained, i128::from(steps[0].amount_out), "{name}");
    }
}

/// **The same executable at a second address**, the bench's payer its
/// upgrade authority and so the admin its `INIT_CONFIG` makes.
fn own_deploy(market: &mut Market, reference: &dad_assembler::Deploy) -> (Deploy, Address) {
    let deploy = Deploy::at(Address::new_from_array([42; 32]));
    let image = market.swap_program();
    let elf = dad_conformance::prove::loaded(&reference.program, &image, &programs_dir()).unwrap();
    // The same executable, held as the reference deploy's is.
    market.programs.insert(deploy.program, image);
    let bench = &mut market.bench;
    bench
        .svm
        .add_program_with_loader(deploy.program, &elf, image.loader)
        .unwrap();
    let admin = bench.payer;
    // LiteSVM loads an immutable program by default. Supply the fixture's
    // upgrade authority in the loader header, leaving the ELF alone.
    let mut stored = bench.account(&deploy.programdata).unwrap();
    stored.data[12] = 1;
    stored.data[13..45].copy_from_slice(admin.as_ref());
    bench.svm.set_account(deploy.programdata, stored).unwrap();
    (deploy, admin)
}

/// An admin instruction of `deploy` the tool does not write, signed by
/// `admin`.
fn admin_ix(deploy: &Deploy, admin: Address, data: &[u8]) -> Instruction {
    Instruction {
        program_id: deploy.program,
        accounts: vec![
            AccountMeta::new(admin, true),
            AccountMeta::new(deploy.config, false),
        ],
        data: data.to_vec(),
    }
}

/// The program refused `why` with `error`.
fn refused_with(why: &str, error: SwapError) {
    assert!(
        why.contains(&format!("Custom({})", error.code())),
        "wanted {}: {why}",
        error.name()
    );
}

/// **A pause touches only the pause, and a venue's number is unique but
/// the admin's to change**, on the executable, at a deploy of its own:
///
/// - `SET_PAUSE` flips one bit of the config and no other byte; a route
///   built before it is refused `Paused`, and lands again once resumed;
///   the admin's instructions keep working while swaps are paused;
/// - `SET_PARAMS` keeps the pause it finds, and one that names the pause
///   is refused;
/// - a row whose venue number another live row holds is refused, in a new
///   slot or as an update; a live row's number changes to a free one; a
///   tombstone frees its number.
#[test]
fn a_pause_touches_only_the_pause_and_a_venue_number_is_unique_but_can_change() {
    let mut market = Market::of(&["raydium-cpmm-sol-usdc"]);
    let reference = market.deploy(&[]);
    let (deploy, admin) = own_deploy(&mut market, &reference);
    let params = Params {
        fee_authority: [5; 32],
        max_fee_bps: 30,
        max_slack_bps: 10_000,
        flags: CFG_FEE_PINNED,
        t22_denied_ext: CANONICAL_T22_DENIED,
    };
    let config = |market: &Market| market.bench.account(&deploy.config).unwrap().data;
    market
        .bench
        .send(&[deploy.init_config(admin, &params).unwrap()])
        .unwrap();
    let venue = &dad_venue_raydium_cpmm::MODULE;
    let ours = row(venue).unwrap();
    market
        .bench
        .send(&[deploy.set_venue(admin, 0, &ours)])
        .unwrap();
    let on_it = dad_assembler::Deploy {
        program: deploy.program,
        config: deploy.config,
        config_data: config(&market),
        program_bytes: reference.program_bytes,
    };
    let pool = market.pool(venue);
    let steps = chain(&market.bench, &[&*pool], WRAPPED_SOL_MINT, 100_000_000);
    let route: Vec<(&dyn Pool, Step)> = vec![(&*pool, steps[0])];
    let built = market
        .build(
            &on_it,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &market.bench.chain(),
        )
        .unwrap();
    land(&market, &built, &built.instructions).unwrap();

    // The pause: one bit, and the route refused.
    let before = config(&market);
    market.bench.send(&[deploy.set_pause(admin, true)]).unwrap();
    let paused = config(&market);
    let moved: Vec<usize> = (0..before.len())
        .filter(|&at| before[at] != paused[at])
        .collect();
    assert_eq!(moved, [OFF_FLAGS], "the pause wrote another byte");
    assert_eq!(paused[OFF_FLAGS] ^ before[OFF_FLAGS], CFG_PAUSED as u8);
    refused_with(
        &land(&market, &built, &built.instructions).unwrap_err(),
        SwapError::Paused,
    );

    // The admin works while paused; the parameters leave the pause alone,
    // and one that names it is refused.
    let renewed = Params {
        max_fee_bps: 10,
        flags: CFG_FEE_PINNED | CFG_IX_GUARD_OFF,
        ..params
    };
    market
        .bench
        .send(&[deploy.set_params(admin, &renewed).unwrap()])
        .unwrap();
    let held = config(&market);
    let view = ConfigView::new(&held).unwrap();
    assert!(view.paused() && view.fee_pinned() && view.ix_guard_off());
    assert_eq!(view.max_fee_bps(), 10);
    let naming = Params {
        flags: CFG_PAUSED,
        ..params
    };
    refused_with(
        &market
            .bench
            .send(&[admin_ix(&deploy, admin, &encode_set_params(&naming))])
            .unwrap_err(),
        SwapError::BadAdminArgs,
    );
    assert_eq!(config(&market), held);
    market
        .bench
        .send(&[deploy.set_params(admin, &params).unwrap()])
        .unwrap();
    market
        .bench
        .send(&[deploy.set_pause(admin, false)])
        .unwrap();
    assert_eq!(config(&market), before, "resumed, as it was");
    land(&market, &built, &built.instructions).unwrap();

    // A venue's number is unique among the live rows.
    let other = &dad_venue_pumpswap::MODULE;
    let theirs = row(other).unwrap();
    let numbered = |row: &[u8; ROW_LEN], id: u16| {
        let mut row = *row;
        row[ROW_VENUE_ID..ROW_VENUE_ID + 2].copy_from_slice(&id.to_le_bytes());
        row
    };
    let cpmm = venue.info().id.0;
    let pumpswap = other.info().id.0;
    refused_with(
        &market
            .bench
            .send(&[deploy.set_venue(admin, 1, &numbered(&theirs, cpmm))])
            .unwrap_err(),
        SwapError::BadAdminArgs,
    );
    market
        .bench
        .send(&[deploy.set_venue(admin, 1, &theirs)])
        .unwrap();
    // The admin changes a live row's number: to a free one, not to one
    // another live row holds.
    let free = cpmm.max(pumpswap) + 1;
    market
        .bench
        .send(&[deploy.set_venue(admin, 0, &numbered(&ours, free))])
        .unwrap();
    let held = config(&market);
    let view = ConfigView::new(&held).unwrap();
    assert_eq!(view.row(0).unwrap().venue_id(), free);
    assert_eq!(
        view.row(0).unwrap().program_id(),
        venue.info().program.as_array()
    );
    refused_with(
        &market
            .bench
            .send(&[deploy.set_venue(admin, 0, &numbered(&ours, pumpswap))])
            .unwrap_err(),
        SwapError::BadAdminArgs,
    );
    // A tombstone holds no number.
    market
        .bench
        .send(&[admin_ix(&deploy, admin, &encode_tombstone_venue(1))])
        .unwrap();
    market
        .bench
        .send(&[deploy.set_venue(admin, 0, &numbered(&ours, pumpswap))])
        .unwrap();
    let held = config(&market);
    assert_eq!(
        ConfigView::new(&held).unwrap().row(0).unwrap().venue_id(),
        pumpswap
    );
}

#[test]
fn the_config_is_made_of_the_public_modules_rows_and_nothing_else() {
    let mut market = Market::of(&[]);
    let venues = public();
    let deploy = market.deploy(&venues);
    let ids: Vec<u16> = rows_are_public(&deploy.config_data)
        .unwrap()
        .into_iter()
        .map(|id| id.0)
        .collect();
    let public_ids: Vec<u16> = venues.iter().map(|venue| venue.info().id.0).collect();
    assert_eq!(ids, public_ids);
    // What the bench holds at the config's address is what was made.
    let held = market.bench.account(&deploy.config).unwrap();
    assert_eq!(held.data, deploy.config_data);
    assert_eq!(held.owner, Address::new_from_array(PROGRAM_ID));
    // The program's data loads at the length its case recorded.
    assert_eq!(deploy.program_bytes, market.swap_program().image);
    println!(
        "a config of {} public rows, made in the test",
        public_ids.len()
    );
}

#[test]
fn no_case_holds_an_account_of_the_swap_program() {
    let program = Address::new_from_array(PROGRAM_ID);
    let (config, _) = dad_wire::pda::config_pda(&PROGRAM_ID);
    let config = Address::new_from_array(config);
    let mut held = 0;
    for dir in [cases_dir(), routes_dir()] {
        if !dir.is_dir() {
            continue;
        }
        for (name, case) in cases(&dir, "").unwrap() {
            assert!(
                case.accounts
                    .iter()
                    .all(|(key, account)| *key != config && account.owner != program),
                "{name} holds an account of the swap program"
            );
            assert!(!case.absent.contains(&config), "{name}");
            held += 1;
        }
    }
    println!("cases with no account of the swap program: {held}");
    assert!(held > 0);
}

#[test]
fn a_row_no_public_module_declares_is_not_public() {
    let mut market = Market::of(&[]);
    let venues: [&dyn Venue; 2] = [&dad_venue_raydium_cpmm::MODULE, &dad_venue_pumpswap::MODULE];
    let deploy = market.deploy(&venues);
    assert!(rows_are_public(&deploy.config_data).is_ok());

    // A row of a program no public module is of, in the third slot.
    let mut data = deploy.config_data.clone();
    let mut row = dad_venue_raydium_cpmm::MODULE
        .row()
        .of(dad_venue_raydium_cpmm::MODULE.info())
        .unwrap()
        .encode();
    row[..32].copy_from_slice(&[7; 32]);
    let mut written = ConfigMut::new(&mut data).unwrap();
    assert!(written.set_row(2, &row));
    written.set_n_slots(3);
    let why = rows_are_public(&data).unwrap_err();
    assert!(why.starts_with("slot 2: "), "{why}");

    // A public venue's row written otherwise than its module declares it.
    let mut data = deploy.config_data;
    let mut row: [u8; ROW_LEN] = dad_venue_pumpswap::MODULE
        .row()
        .of(dad_venue_pumpswap::MODULE.info())
        .unwrap()
        .encode();
    row[34] ^= 1;
    assert!(ConfigMut::new(&mut data).unwrap().set_row(1, &row));
    let why = rows_are_public(&data).unwrap_err();
    assert!(why.starts_with("slot 1: "), "{why}");
}

/// **Every program a route case names is one the "programs are held"
/// lane holds**: that lane (`fetch`) reads the cases at the top of the
/// cases' folder, and a route case is one folder down. Each of a route
/// case's programs is named by a case at the top exactly as the route
/// case names it (its executable's hash, the slot of its deploy, the
/// length of its account), so the lane holds it and holds it to the
/// chain.
#[test]
fn every_program_a_route_case_names_is_one_the_lane_holds() {
    let top = cases(&cases_dir(), "").unwrap();
    let mut held = 0;
    for (name, case) in cases(&routes_dir(), "").unwrap() {
        for (address, program) in &case.programs {
            assert!(
                top.iter()
                    .any(|(_, other)| other.programs.get(address) == Some(program)),
                "routes/{name}: {address} at {} is named by no case the lane reads",
                program.sha256_hex()
            );
            held += 1;
        }
    }
    println!("programs of route cases the lane holds: {held}");
    assert!(held > 0);
}
