//! **`/venues` says of every public module what clients read of it**: its
//! label, the spellings it lists, how it prices, where a quote reads its
//! depth, how a pinned output is priced, on which sides its program pins
//! one, and how a split through its pools is priced, word for word and in
//! their order.
//!
//! Each module states, in its own `Info::words`, the words its kind and
//! its inverse do not give and the spellings it lists where they are not
//! its aliases; the row is written by the function `/venues` is answered
//! with. Each spelling listed names its venue. The table is in the order
//! of the folders of `venues/`, which `dad_modules::public` follows and
//! `tests/labels.rs` holds against the folders.

use dad_api::shapes::Oracle;
use dad_api::venues::{self, Facts};
use dad_api::English;

/// One public module's row of `/venues`, as clients read it.
struct Row {
    folder: &'static str,
    dex: &'static str,
    aliases: &'static [&'static str],
    /// `pricing`, `depth`, `exactOut`, `onchainExactOut`, `split`.
    words: [&'static str; 5],
}

/// Each folder of `venues/`, and its row.
const ROWS: [Row; 67] = [
    Row {
        folder: "add-decimals",
        dex: "Saber (Decimals)",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "aldrin",
        dex: "Aldrin",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "archer",
        dex: "Archer",
        aliases: &[],
        words: ["walk", "walk", "numeric", "none", "walk"],
    },
    Row {
        folder: "bankineco",
        dex: "Perena Star V2",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "bonkswap",
        dex: "Bonkswap",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "boop-fun",
        dex: "Boop.fun",
        aliases: &["Boop"],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "byreal",
        dex: "Byreal",
        aliases: &["byreal"],
        words: ["walk", "tick_walk", "closed_form", "both", "walk"],
    },
    Row {
        folder: "crema",
        dex: "Crema",
        aliases: &[],
        words: ["walk", "tick_walk", "closed_form", "both", "walk"],
    },
    Row {
        folder: "deriverse",
        dex: "Deriverse",
        aliases: &[],
        words: ["walk", "walk", "numeric", "none", "walk"],
    },
    Row {
        folder: "dexlab",
        dex: "DexLab",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "dlmm-pro",
        dex: "Meteora DLMM Pro",
        aliases: &[],
        words: ["walk", "tick_walk", "numeric", "none", "walk"],
    },
    Row {
        folder: "fluxbeam",
        dex: "FluxBeam",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "gavel",
        dex: "Gavel",
        aliases: &["Plasma"],
        words: ["curve", "financials", "closed_form", "both", "independent"],
    },
    Row {
        folder: "guacswap",
        dex: "Guacswap",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "heaven",
        dex: "Heaven",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "helium",
        dex: "Helium Network",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "huma",
        dex: "Huma",
        aliases: &[],
        words: ["vault_cp", "financials", "numeric", "none", "shared_vault"],
    },
    Row {
        folder: "hylo-exchange",
        dex: "Hylo Exchange",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "shared_vault"],
    },
    Row {
        folder: "jup-earn",
        dex: "Jupiter Lend Earn",
        aliases: &[],
        words: [
            "vault_cp",
            "financials",
            "closed_form",
            "sell_only",
            "shared_vault",
        ],
    },
    Row {
        folder: "juplend",
        dex: "JupLend AMM",
        aliases: &[],
        words: [
            "vault_cp",
            "financials",
            "closed_form",
            "both",
            "shared_vault",
        ],
    },
    Row {
        folder: "m-swap",
        dex: "M Swap",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "closed_form",
            "both",
            "shared_vault",
        ],
    },
    Row {
        folder: "manifest",
        dex: "Manifest",
        aliases: &[],
        words: ["walk", "walk", "numeric", "none", "walk"],
    },
    Row {
        folder: "memefun",
        dex: "MemeFun",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "metadao",
        dex: "MetaDAO",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "meteora-damm-v1",
        dex: "Meteora DAMM V1",
        aliases: &[
            "MeteoraDamm",
            "MeteoraDAMM",
            "dammv1",
            "damm1",
            "meteora-damm",
            "Meteora",
        ],
        words: ["vault_cp", "financials", "numeric", "none", "shared_vault"],
    },
    Row {
        folder: "meteora-damm-v2",
        dex: "Meteora DAMM V2",
        aliases: &["MeteoraDammV2", "dammv2", "damm2", "cpamm", "cp-amm"],
        words: ["curve", "financials", "closed_form", "both", "independent"],
    },
    Row {
        folder: "meteora-dbc",
        dex: "Meteora DBC",
        aliases: &[
            "MeteoraDBC",
            "dbc",
            "meteora-dynamic-bonding-curve",
            "MeteoraDynamicBondingCurve",
        ],
        words: ["curve", "financials", "closed_form", "both", "curve"],
    },
    Row {
        folder: "meteora-dlmm",
        dex: "Meteora DLMM",
        aliases: &["MeteoraDLMM", "dlmm"],
        words: ["walk", "bin_walk", "closed_form", "both", "walk"],
    },
    Row {
        folder: "moonit",
        dex: "Moonit",
        aliases: &["Moonshot"],
        words: ["curve", "financials", "closed_form", "both", "curve"],
    },
    Row {
        folder: "omnipair",
        dex: "Omnipair",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "openbook-v2",
        dex: "OpenBook V2",
        aliases: &[],
        words: ["walk", "walk", "numeric", "none", "walk"],
    },
    Row {
        folder: "orca-v1",
        dex: "Orca V1",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "orca-v2",
        dex: "Orca V2",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "orca-whirlpool",
        dex: "Orca Whirlpool",
        aliases: &["Orca", "OrcaWhirlpool", "whirlpool"],
        words: ["walk", "tick_walk", "closed_form", "both", "walk"],
    },
    Row {
        folder: "pancakeswap",
        dex: "PancakeSwap",
        aliases: &["pancakeswap"],
        words: ["walk", "tick_walk", "closed_form", "both", "walk"],
    },
    Row {
        folder: "penguin",
        dex: "Penguin",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "perena",
        dex: "Perena",
        aliases: &[],
        words: ["curve", "financials", "closed_form", "both", "independent"],
    },
    Row {
        folder: "pumpfun",
        dex: "PumpFun",
        aliases: &[
            "Pumpfun",
            "pump",
            "pump.fun",
            "PumpFunBc",
            "pumpfun-bc",
            "Pumpfun Bonding Curve",
        ],
        words: ["curve", "financials", "closed_form", "buy_only", "curve"],
    },
    Row {
        folder: "pumpswap",
        dex: "PumpSwap",
        aliases: &[
            "Pumpswap",
            "pump-swap",
            "pumpamm",
            "pump-amm",
            "Pumpfun AMM",
            "Pump.fun Amm",
        ],
        words: [
            "vault_cp",
            "vault_balances",
            "closed_form",
            "buy_only",
            "independent",
        ],
    },
    Row {
        folder: "raydium-clmm",
        dex: "Raydium CLMM",
        aliases: &["RaydiumCL", "RaydiumCLMM", "clmm"],
        words: ["walk", "tick_walk", "closed_form", "both", "walk"],
    },
    Row {
        folder: "raydium-cpmm",
        dex: "Raydium CPMM",
        aliases: &["RaydiumCPMM", "cpmm", "raydium-cp-swap", "raydiumcpswap"],
        words: [
            "vault_cp",
            "vault_balances",
            "closed_form",
            "both",
            "independent",
        ],
    },
    Row {
        folder: "raydium-launchlab",
        dex: "RaydiumLaunchpad",
        aliases: &[
            "Raydium Launchpad",
            "launchpad",
            "launchlab",
            "RaydiumLaunchLab",
        ],
        words: ["curve", "financials", "closed_form", "both", "curve"],
    },
    Row {
        folder: "raydium-v4",
        dex: "Raydium AMM V4",
        aliases: &[
            "RaydiumV4",
            "RaydiumAMM",
            "raydium-v4",
            "v4",
            "ammv4",
            "Raydium",
        ],
        words: [
            "vault_cp",
            "vault_balances",
            "closed_form",
            "both",
            "independent",
        ],
    },
    Row {
        folder: "rise",
        dex: "Rise",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "saber",
        dex: "Saber",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "sanctum-infinity",
        dex: "Sanctum Infinity",
        aliases: &[],
        words: ["curve", "financials", "closed_form", "both", "shared_vault"],
    },
    Row {
        folder: "sanctum-multi",
        dex: "Sanctum Multi",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "sanctum-single",
        dex: "Sanctum Single",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "sanctum-sols",
        dex: "Sanctum SOLS",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "saros",
        dex: "Saros",
        aliases: &["saros-amm"],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "saros-dlmm",
        dex: "Saros DLMM",
        aliases: &[],
        words: ["walk", "bin_walk", "closed_form", "both", "walk"],
    },
    Row {
        folder: "scale-amm",
        dex: "Scale Amm",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "sendfun-amm",
        dex: "send.fun AMM",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "sendfun-launchpad",
        dex: "send.fun Launchpad",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "solayer",
        dex: "Solayer",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "stabble-clmm",
        dex: "Stabble CLMM",
        aliases: &[],
        words: ["walk", "tick_walk", "closed_form", "both", "walk"],
    },
    Row {
        folder: "stabble-stable",
        dex: "Stabble Stable Swap",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "independent"],
    },
    Row {
        folder: "stabble-weighted",
        dex: "Stabble Weighted Swap",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "independent"],
    },
    Row {
        folder: "stableswap",
        dex: "Stableswap",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "shared_vault",
        ],
    },
    Row {
        folder: "stake-pool",
        dex: "SPL Stake Pool",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "stepn",
        dex: "StepN",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "token-swap",
        dex: "Token Swap",
        aliases: &["spl-token-swap"],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "trends",
        dex: "Trends",
        aliases: &[],
        words: ["curve", "financials", "numeric", "none", "curve"],
    },
    Row {
        folder: "vault-liquid",
        dex: "VaultLiquidUnstake",
        aliases: &[],
        words: ["curve", "financials", "closed_form", "buy_only", "curve"],
    },
    Row {
        folder: "virtuals",
        dex: "Virtuals",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "closed_form",
            "buy_only",
            "independent",
        ],
    },
    Row {
        folder: "voltr",
        dex: "Voltr",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
    Row {
        folder: "xorca",
        dex: "XOrca",
        aliases: &[],
        words: [
            "vault_cp",
            "vault_balances",
            "numeric",
            "none",
            "independent",
        ],
    },
];

/// What the router knows of a venue, which no word of the table reads.
fn facts() -> Facts {
    Facts {
        wire_safe: true,
        buildable: true,
        servable: true,
        declined: None,
        max_age_slots: 300,
        indexed_pools: 0,
        oracle: Oracle {
            verdict: "nodata".into(),
            bars_since: String::new(),
            model_bar_bps: 0,
            over_bar_bps: 0,
            drift_bar_bps: 0,
            model_floor_units: 0,
            fills: 0,
            model_n: 0,
            model_abs_max_bps: 0,
            model_over_max_bps: 0,
            drift_abs_max_bps: 0,
            wire_breaches: 0,
            breach: None,
            violations: Vec::new(),
        },
        verified: None,
        build: None,
        routable: None,
        pools: None,
    }
}

#[test]
fn every_public_module_is_listed_in_todays_words() {
    let public = dad_modules::public();
    assert_eq!(public.len(), ROWS.len());
    let facts = facts();
    for (module, today) in public.iter().zip(ROWS) {
        let info = module.venue().info();
        let row = venues::row(info, &facts, &English);
        let folder = today.folder;
        assert_eq!(row.dex, today.dex, "venues/{folder}");
        assert_eq!(row.aliases, today.aliases, "venues/{folder}");
        assert_eq!(
            [
                row.pricing.as_str(),
                row.depth.as_str(),
                row.exact_out.as_str(),
                row.onchain_exact_out.as_str(),
                row.split.as_str(),
            ],
            today.words,
            "venues/{folder}"
        );
        // Every spelling listed names the venue.
        for alias in today.aliases {
            assert!(info.answers_to(alias), "venues/{folder}: {alias}");
        }
    }
}

/// **What the router answers on `/venues` before it is ready**, for each
/// public venue in the order of its rows: its label, and whether its steps
/// go inside a route (`wireSafe`, as its module states a row of the `swap`
/// program's config). Every one is `buildable` and `servable`, declines
/// nothing, holds no pool, and has no verdict.
const BEFORE_READY: [(&str, bool); 67] = [
    ("PumpFun", true),
    ("PumpSwap", true),
    ("Raydium AMM V4", true),
    ("Raydium CPMM", true),
    ("Raydium CLMM", true),
    ("RaydiumLaunchpad", true),
    ("Meteora DAMM V1", true),
    ("Meteora DAMM V2", true),
    ("Meteora DLMM", true),
    ("Meteora DBC", true),
    ("Orca Whirlpool", true),
    ("Heaven", true),
    ("Moonit", true),
    ("FluxBeam", true),
    ("Byreal", true),
    ("Archer", true),
    ("Manifest", true),
    ("Deriverse", true),
    ("PancakeSwap", true),
    ("Meteora DLMM Pro", true),
    ("JupLend AMM", true),
    ("Saber", true),
    ("Saber (Decimals)", true),
    ("Stabble Stable Swap", true),
    ("Stabble Weighted Swap", true),
    ("Stableswap", true),
    ("Perena", true),
    ("Perena Star V2", true),
    ("Sanctum SOLS", true),
    ("SPL Stake Pool", true),
    ("Sanctum Single", true),
    ("Sanctum Multi", true),
    ("Solayer", true),
    ("XOrca", true),
    ("VaultLiquidUnstake", true),
    ("Helium Network", true),
    ("Jupiter Lend Earn", true),
    ("Huma", true),
    ("Voltr", true),
    ("Sanctum Infinity", true),
    ("Hylo Exchange", true),
    ("Orca V1", true),
    ("Orca V2", true),
    ("Token Swap", true),
    ("Aldrin", true),
    ("Crema", true),
    ("Bonkswap", true),
    ("DexLab", true),
    ("StepN", true),
    ("Penguin", true),
    ("Guacswap", true),
    ("Saros", true),
    ("Saros DLMM", true),
    ("Stabble CLMM", true),
    ("Omnipair", true),
    ("Scale Amm", true),
    ("Boop.fun", true),
    ("MemeFun", true),
    ("Trends", true),
    ("Virtuals", true),
    ("MetaDAO", true),
    ("send.fun AMM", true),
    ("send.fun Launchpad", true),
    ("Rise", true),
    ("M Swap", true),
    ("Gavel", true),
    ("OpenBook V2", true),
];

/// **Before the router has started, `/venues` answers as it does while not
/// ready**: every public venue in its row's order, `buildable` and
/// `servable`, no `declined`, no pool, no verdict; `wireSafe` as its module
/// states a row (red: every row unbuildable, unservable and declined "the
/// router is starting").
#[test]
fn before_the_router_starts_venues_answer_as_before_it_was_ready() {
    let public = dad_modules::public();
    let venues: Vec<_> = public.iter().map(|m| m.venue()).collect();
    let rows = dad_router::venues::starting_rows(&venues);
    let body = venues::body(rows.iter().map(|(info, facts)| (*info, facts)), &English);
    assert_eq!(body.venues.len(), BEFORE_READY.len());
    for (row, (dex, wire_safe)) in body.venues.iter().zip(BEFORE_READY) {
        assert_eq!(row.dex, dex);
        assert!(row.buildable && row.servable, "{dex}");
        assert_eq!(row.declined, None, "{dex}");
        assert_eq!(row.indexed_pools, 0, "{dex}");
        assert_eq!(row.oracle.verdict, "nodata", "{dex}");
        assert_eq!(row.wire_safe, wire_safe, "{dex}");
    }
}

/// **A deploy slot names one build**: a router takes a program for a build
/// proved by the slot its header says alone, with no hash of its code, so
/// every build a module names says the slot it was deployed at, and two
/// that name one slot of one program name one hash (red: a slot copied from
/// another build's row).
#[test]
fn a_deploy_slot_names_one_build() {
    let public = dad_modules::public();
    let builds: Vec<_> = (public.iter())
        .flat_map(|m| m.venue().info().proved)
        .collect();
    assert!(builds.len() >= public.len(), "{} builds", builds.len());
    // A program of loader v2 has no header and no deploy slot: its build is
    // taken by the hash of its code alone, and says slot 0.
    let old_loader = |build: &dad_venue::ProgramBuild| {
        (public.iter()).any(|m| {
            let info = m.venue().info();
            info.program == build.program && matches!(info.image, dad_venue::Image::Account(_))
        })
    };
    for build in &builds {
        assert!(build.deployed_slot > 0 || old_loader(build), "{build:?}");
        let same = |b: &&&dad_venue::ProgramBuild| {
            b.program == build.program && b.deployed_slot == build.deployed_slot
        };
        for other in builds.iter().filter(same) {
            assert_eq!(other.sha256, build.sha256, "{build:?}");
        }
    }
}

/// **No venue's pools belong to a program every transaction names**: the
/// router asks its feed for the transactions of the programs that own them
/// (`dad_venue::Info::pool_owners`), and one of these would bring the
/// chain's.
#[test]
fn no_venues_pools_are_owned_by_a_program_everyone_calls() {
    let everyones = [
        "11111111111111111111111111111111",
        "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA",
        "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb",
        "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL",
        "ComputeBudget111111111111111111111111111111",
    ];
    for module in dad_modules::public() {
        let info = module.venue().info();
        assert!(info.pool_owners().next().is_some(), "{}", info.name);
        for owner in info.pool_owners() {
            assert!(
                !everyones.contains(&owner.to_string().as_str()),
                "{}",
                info.name
            );
        }
    }
}
