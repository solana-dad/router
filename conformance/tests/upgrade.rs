//! **A program upgraded under the router**, on the bench: the guard reads
//! a program's build where the chain keeps it, flags the venue in the
//! slot an upgrade writes it, and lifts the flag on a build the module was
//! proved on.
//!
//! - Every executable the bench holds, put in a program data account the
//!   way the upgradeable loader lays one out (its header, the code, zeros
//!   after it), is named by `dad_verify` with the hash the bench names it
//!   by, and the slot of its deploy read back: what the guard hashes is
//!   what the conformance proofs ran.
//! - The Raydium AMM v4 program, loaded at its address as its case has it,
//!   is upgraded in the SVM to another executable at a later slot: its
//!   own account is the same bytes before and after, its data account
//!   holds the new code and the slot of the upgrade; the guard, told of
//!   the data account's write, flags the venue in that slot before the
//!   hash, names the new build once hashed, and lifts the flag when the
//!   proved build is deployed again. The program's own account is not
//!   followed: told of it, the guard would see nothing change.
//! - The `swap` program's build the repository accepts is the one its
//!   case records as deployed.
//! - The token programs' builds a router holds them to are the ones every
//!   case runs; and on the recorded market, an upgrade of either holds
//!   out the pools whose legs move a token of it, counted.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_conformance::case::{cases, Program};
use dad_conformance::proof::{cases_dir, programs_dir, recorded};
use dad_venue::{Address, Venue};
use dad_venue_raydium_v4::MODULE;
use dad_verify::image::{self, Holder};
use dad_verify::{
    Guard, Origin, Status, Subject, Unverified, Why, Written, SWAP_BUILDS, TOKEN_BUILDS,
};

/// Every program the cases name, once, by its address.
fn programs() -> BTreeMap<Address, Program> {
    let all = cases(&cases_dir(), "").unwrap_or_else(|why| panic!("{why}"));
    let mut programs = BTreeMap::new();
    for (_, case) in all {
        programs.extend(case.programs);
    }
    programs
}

/// The upgradeable loader's data account for `code`, deployed at `slot`,
/// with `room` zeros after the code.
fn data_account(code: &[u8], slot: u64, room: usize) -> Vec<u8> {
    let mut data = 3u32.to_le_bytes().to_vec();
    data.extend_from_slice(&slot.to_le_bytes());
    data.resize(image::PROGRAM_DATA_HEADER, 0);
    data.extend_from_slice(code);
    data.resize(data.len() + room, 0);
    data
}

/// **What the guard hashes is what the bench ran**: each executable the
/// cases name, in a data account with room after it, or alone as an
/// older loader keeps it, is named by the hash the bench gives it, its
/// deploy's slot read back.
#[test]
fn every_executable_the_bench_holds_is_named_by_the_guard_as_the_bench_names_it() {
    let dir = programs_dir();
    let programs = programs();
    assert!(programs.len() >= 20, "{} programs", programs.len());
    for (address, program) in &programs {
        let code = program
            .executable(&dir)
            .unwrap_or_else(|why| panic!("{address}: {why}"));
        let holder = if program.loader == dad_conformance::rpc::UPGRADEABLE_LOADER {
            Holder::ProgramData
        } else {
            Holder::Program
        };
        let data = match holder {
            Holder::ProgramData => data_account(&code, program.deployed_slot, 4_096),
            Holder::Program => code.clone(),
        };
        let read = image::read(holder, &data).unwrap_or_else(|why| panic!("{address}: {why:?}"));
        assert_eq!(read.sha256, program.sha256, "{address}");
        assert_eq!(read.len, Some(program.len), "{address}");
        assert_eq!(
            read.deployed_slot,
            (holder == Holder::ProgramData).then_some(program.deployed_slot),
            "{address}"
        );
    }
}

/// **A swapped executable is flagged in its slot.** The program upgraded
/// in the SVM: the venue unverified in the slot of the upgrade, before
/// the hash, then named by the new build's hash; verified again once the
/// proved build is back (red: the program's own account followed, which
/// an upgrade leaves as it was).
#[test]
fn a_swapped_executable_is_flagged_in_the_slot_it_is_deployed() {
    let info = MODULE.info();
    let (_, case, mut bench) = recorded("raydium-v4-")
        .into_iter()
        .next()
        .expect("a case of the venue");
    let dir = programs_dir();
    let proved = case.programs[&info.program]
        .executable(&dir)
        .expect("the proved build");
    let other = programs()[&Address::new_from_array(dad_wire::consts::PROGRAM_ID)]
        .executable(&dir)
        .expect("another build");
    let guard = Guard::new(vec![Subject::of_venue(info)], &[]);
    let data_key = image::program_data(&info.program).expect("its data account");
    assert_eq!(guard.followed(&data_key), Some(0));
    assert_eq!(guard.followed(&info.program), None);

    // What the chain holds of the program, at a slot.
    let held = |bench: &dad_conformance::Bench| {
        let own = bench.account(&info.program).expect("the program").data;
        let data: Arc<[u8]> = bench.account(&data_key).expect("its data").data.into();
        (own, data)
    };
    let told = |guard: &Guard, slot: u64, data: Arc<[u8]>| match guard.written(
        &data_key,
        slot,
        Some(data),
        Origin::Feed,
    ) {
        Written::Marked(Some(mark)) => mark,
        other => panic!("not marked: {other:?}"),
    };

    let first = case.slot;
    let (own_before, data) = held(&bench);
    assert!(guard.hashed(told(&guard, first, data).hash()));
    assert_eq!(guard.status(0), Status::Verified);

    // The upgrade, ten slots on.
    let upgraded = first + 10;
    bench.svm.warp_to_slot(upgraded);
    bench
        .svm
        .add_program_with_loader(
            info.program,
            &other,
            Address::new_from_array(dad_wire::consts::BPF_LOADER_UPGRADEABLE),
        )
        .expect("upgraded");
    let (own_after, data) = held(&bench);
    assert_eq!(
        own_after, own_before,
        "an upgrade leaves the program's own account as it was"
    );
    assert_eq!(image::deployed_slot(&data), Some(upgraded));
    let mark = told(&guard, upgraded, data);
    assert_eq!(
        guard.status(0),
        Status::Unverified(Unverified {
            program: info.program,
            sha256: None,
            slot: upgraded,
            why: Why::Hashing,
        }),
        "flagged in the slot, before the hash"
    );
    assert!(guard.hashed(mark.hash()));
    assert_eq!(
        guard.status(0),
        Status::Unverified(Unverified {
            program: info.program,
            sha256: Some(SWAP_BUILDS[0].sha256),
            slot: upgraded,
            why: Why::Build,
        })
    );

    // The proved build deployed again.
    let back = upgraded + 5;
    bench.svm.warp_to_slot(back);
    bench
        .svm
        .add_program_with_loader(
            info.program,
            &proved,
            Address::new_from_array(dad_wire::consts::BPF_LOADER_UPGRADEABLE),
        )
        .expect("deployed again");
    let (own, data) = held(&bench);
    assert_eq!(own, own_before);
    assert!(guard.hashed(told(&guard, back, data).hash()));
    assert_eq!(guard.status(0), Status::Verified);
}

/// The `swap` program's build a router accepts by default is the one its
/// case records as deployed at the reference deploy.
#[test]
fn the_swap_build_the_repository_accepts_is_the_one_its_case_runs() {
    let (_, case) = cases(&cases_dir(), "swap-deploy")
        .unwrap_or_else(|why| panic!("{why}"))
        .into_iter()
        .find(|(name, _)| name == "swap-deploy")
        .expect("the case of the swap program");
    let [build] = SWAP_BUILDS else {
        panic!("one build");
    };
    let program = &case.programs[&build.program];
    assert_eq!(program.sha256, build.sha256);
    assert_eq!(program.deployed_slot, build.deployed_slot);
}

/// **The token programs' builds a router is held to are the ones every
/// case runs**: SPL Token and Token-2022, each by the hash of its
/// executable and the slot of its deploy, under the upgradeable loader,
/// in every case that runs a token program (all but the `swap` program's
/// own); the associated token program, under a loader that cannot
/// upgrade, is not one of them.
#[test]
fn the_token_programs_builds_are_the_ones_every_case_runs() {
    let all = cases(&cases_dir(), "").unwrap_or_else(|why| panic!("{why}"));
    let ata = dad_token::address::ASSOCIATED_TOKEN_PROGRAM;
    let mut held = 0;
    for (name, case) in &all {
        if !TOKEN_BUILDS
            .iter()
            .any(|b| case.programs.contains_key(&b.program))
        {
            continue;
        }
        held += 1;
        for build in TOKEN_BUILDS {
            let program = case
                .programs
                .get(&build.program)
                .unwrap_or_else(|| panic!("{name}: {} not run", build.program));
            assert_eq!(program.sha256, build.sha256, "{name}");
            assert_eq!(program.deployed_slot, build.deployed_slot, "{name}");
            assert_eq!(program.loader, dad_conformance::rpc::UPGRADEABLE_LOADER);
        }
        assert_ne!(
            case.programs[&ata].loader,
            dad_conformance::rpc::UPGRADEABLE_LOADER,
            "{name}"
        );
    }
    assert_eq!((held, all.len()), (418, 419), "the cases that run them");
    assert!(TOKEN_BUILDS.iter().all(|b| b.program != ata));
}

/// The modules, by the name of their folder, which their cases' names
/// start with.
fn modules() -> [(&'static str, &'static dyn Venue); 67] {
    [
        ("add-decimals", &dad_venue_add_decimals::MODULE),
        ("aldrin", &dad_venue_aldrin::MODULE),
        ("archer", &dad_venue_archer::MODULE),
        ("bankineco", &dad_venue_bankineco::MODULE),
        ("bonkswap", &dad_venue_bonkswap::MODULE),
        ("boop-fun", &dad_venue_boop_fun::MODULE),
        ("byreal", &dad_venue_byreal::MODULE),
        ("crema", &dad_venue_crema::MODULE),
        ("deriverse", &dad_venue_deriverse::MODULE),
        ("dexlab", &dad_venue_dexlab::MODULE),
        ("dlmm-pro", &dad_venue_dlmm_pro::MODULE),
        ("fluxbeam", &dad_venue_fluxbeam::MODULE),
        ("gavel", &dad_venue_gavel::MODULE),
        ("guacswap", &dad_venue_guacswap::MODULE),
        ("heaven", &dad_venue_heaven::MODULE),
        ("helium", &dad_venue_helium::MODULE),
        ("huma", &dad_venue_huma::MODULE),
        ("hylo-exchange", &dad_venue_hylo_exchange::MODULE),
        ("jup-earn", &dad_venue_jup_earn::MODULE),
        ("juplend", &dad_venue_juplend::MODULE),
        ("m-swap", &dad_venue_m_swap::MODULE),
        ("manifest", &dad_venue_manifest::MODULE),
        ("memefun", &dad_venue_memefun::MODULE),
        ("metadao", &dad_venue_metadao::MODULE),
        ("meteora-damm-v1", &dad_venue_meteora_damm_v1::MODULE),
        ("meteora-damm-v2", &dad_venue_meteora_damm_v2::MODULE),
        ("meteora-dbc", &dad_venue_meteora_dbc::MODULE),
        ("meteora-dlmm", &dad_venue_meteora_dlmm::MODULE),
        ("moonit", &dad_venue_moonit::MODULE),
        ("omnipair", &dad_venue_omnipair::MODULE),
        ("openbook-v2", &dad_venue_openbook_v2::MODULE),
        ("orca-v1", &dad_venue_orca_v1::MODULE),
        ("orca-v2", &dad_venue_orca_v2::MODULE),
        ("orca-whirlpool", &dad_venue_orca_whirlpool::MODULE),
        ("pancakeswap", &dad_venue_pancakeswap::MODULE),
        ("penguin", &dad_venue_penguin::MODULE),
        ("perena", &dad_venue_perena::MODULE),
        ("pumpfun", &dad_venue_pumpfun::MODULE),
        ("pumpswap", &dad_venue_pumpswap::MODULE),
        ("raydium-clmm", &dad_venue_raydium_clmm::MODULE),
        ("raydium-cpmm", &dad_venue_raydium_cpmm::MODULE),
        ("raydium-launchlab", &dad_venue_raydium_launchlab::MODULE),
        ("rise", &dad_venue_rise::MODULE),
        ("sendfun-amm", &dad_venue_sendfun_amm::MODULE),
        ("sendfun-launchpad", &dad_venue_sendfun_launchpad::MODULE),
        ("trends", &dad_venue_trends::MODULE),
        ("virtuals", &dad_venue_virtuals::MODULE),
        ("raydium-v4", &MODULE),
        ("saber", &dad_venue_saber::MODULE),
        ("sanctum-infinity", &dad_venue_sanctum_infinity::MODULE),
        ("sanctum-multi", &dad_venue_sanctum_multi::MODULE),
        ("sanctum-single", &dad_venue_sanctum_single::MODULE),
        ("sanctum-sols", &dad_venue_sanctum_sols::MODULE),
        ("saros", &dad_venue_saros::MODULE),
        ("saros-dlmm", &dad_venue_saros_dlmm::MODULE),
        ("scale-amm", &dad_venue_scale_amm::MODULE),
        ("solayer", &dad_venue_solayer::MODULE),
        ("stabble-clmm", &dad_venue_stabble_clmm::MODULE),
        ("stabble-stable", &dad_venue_stabble_stable::MODULE),
        ("stabble-weighted", &dad_venue_stabble_weighted::MODULE),
        ("stableswap", &dad_venue_stableswap::MODULE),
        ("stake-pool", &dad_venue_stake_pool::MODULE),
        ("stepn", &dad_venue_stepn::MODULE),
        ("token-swap", &dad_venue_token_swap::MODULE),
        ("vault-liquid", &dad_venue_vault_liquid::MODULE),
        ("voltr", &dad_venue_voltr::MODULE),
        ("xorca", &dad_venue_xorca::MODULE),
    ]
}

/// **What an upgrade of a token program holds out on the recorded
/// market**: every recorded pool of every module, a leg each way, which
/// moves both of its mints; a pool is held out by an upgrade of a token
/// program where a mint of it is that program's. SPL Token holds out
/// every pool but those of two Token-2022 mints, for wrapped SOL and USDC
/// are its; Token-2022 holds out the pools of a coin of its own.
#[test]
fn an_upgraded_token_program_holds_out_the_pools_that_move_its_tokens() {
    use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
    let mut pools = 0u32;
    let (mut spl, mut t22) = (0u32, 0u32);
    for (module, venue) in modules() {
        for (name, case, bench) in dad_conformance::proof::each_recorded(&format!("{module}-")) {
            let info = venue.info();
            for (key, account) in &case.accounts {
                if info.role(&account.owner, &account.data) != Some(dad_venue::Role::Pool) {
                    continue;
                }
                let from_a_mint = case
                    .accounts
                    .keys()
                    .flat_map(|mint| venue.derive(mint))
                    .filter(|candidate| candidate.pool == *key);
                let pool = std::iter::once(dad_venue::Candidate::account(*key))
                    .chain(from_a_mint)
                    .find_map(|candidate| venue.open(&candidate, &bench.chain()).ok())
                    .unwrap_or_else(|| panic!("{name}: {key} does not open"));
                let pair = pool.pair();
                let programs = [pair.base.token_program, pair.quote.token_program];
                pools += 1;
                spl += u32::from(programs.contains(&TOKEN_PROGRAM));
                t22 += u32::from(programs.contains(&TOKEN_2022_PROGRAM));
            }
        }
    }
    println!("{pools} pools: SPL Token holds out {spl}, Token-2022 {t22}");
    assert_eq!((pools, spl, t22), (423, 406, 120));
}
