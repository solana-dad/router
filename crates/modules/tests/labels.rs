//! **Every folder of `venues/` is a module of [`dad_modules::public`]**,
//! with the identifier and the label clients read.
//!
//! The table below is held both ways against the repository's folders: a
//! module added to `venues/` without its line in `public()` and here, a
//! module left out of `public()`, and a label changed back to another
//! spelling each fail. Clients branch on the labels: a change to one is a
//! change of the wire, made here on purpose.

use std::path::Path;

/// Each folder of `venues/`, its module's identifier and its label.
const MODULES: [(&str, &str, &str); 67] = [
    ("add-decimals", "SaberDecimals", "Saber (Decimals)"),
    ("aldrin", "Aldrin", "Aldrin"),
    ("archer", "Archer", "Archer"),
    ("bankineco", "PerenaStar", "Perena Star V2"),
    ("bonkswap", "Bonkswap", "Bonkswap"),
    ("boop-fun", "BoopFun", "Boop.fun"),
    ("byreal", "Byreal", "Byreal"),
    ("crema", "Crema", "Crema"),
    ("deriverse", "Deriverse", "Deriverse"),
    ("dexlab", "DexLab", "DexLab"),
    ("dlmm-pro", "MeteoraDlmmPro", "Meteora DLMM Pro"),
    ("fluxbeam", "FluxBeam", "FluxBeam"),
    ("gavel", "Gavel", "Gavel"),
    ("guacswap", "Guacswap", "Guacswap"),
    ("heaven", "Heaven", "Heaven"),
    ("helium", "Helium", "Helium Network"),
    ("huma", "Huma", "Huma"),
    ("hylo-exchange", "HyloExchange", "Hylo Exchange"),
    ("jup-earn", "JupLendEarn", "Jupiter Lend Earn"),
    ("juplend", "JupLend", "JupLend AMM"),
    ("m-swap", "MSwap", "M Swap"),
    ("manifest", "Manifest", "Manifest"),
    ("memefun", "MemeFun", "MemeFun"),
    ("metadao", "MetaDAO", "MetaDAO"),
    ("meteora-damm-v1", "MeteoraDammV1", "Meteora DAMM V1"),
    ("meteora-damm-v2", "MeteoraDammV2", "Meteora DAMM V2"),
    ("meteora-dbc", "MeteoraDbc", "Meteora DBC"),
    ("meteora-dlmm", "MeteoraDlmm", "Meteora DLMM"),
    ("moonit", "Moonit", "Moonit"),
    ("omnipair", "Omnipair", "Omnipair"),
    ("openbook-v2", "OpenBookV2", "OpenBook V2"),
    ("orca-v1", "OrcaV1", "Orca V1"),
    ("orca-v2", "OrcaV2", "Orca V2"),
    ("orca-whirlpool", "OrcaWhirlpool", "Orca Whirlpool"),
    ("pancakeswap", "PancakeSwap", "PancakeSwap"),
    ("penguin", "Penguin", "Penguin"),
    ("perena", "Perena", "Perena"),
    ("pumpfun", "PumpFunBc", "PumpFun"),
    ("pumpswap", "PumpSwap", "PumpSwap"),
    ("raydium-clmm", "RaydiumClmm", "Raydium CLMM"),
    ("raydium-cpmm", "RaydiumCpmm", "Raydium CPMM"),
    ("raydium-launchlab", "RaydiumLaunchLab", "RaydiumLaunchpad"),
    ("raydium-v4", "RaydiumV4", "Raydium AMM V4"),
    ("rise", "Rise", "Rise"),
    ("saber", "Saber", "Saber"),
    ("sanctum-infinity", "SanctumInfinity", "Sanctum Infinity"),
    ("sanctum-multi", "SanctumMulti", "Sanctum Multi"),
    ("sanctum-single", "SanctumSingle", "Sanctum Single"),
    ("sanctum-sols", "SanctumSols", "Sanctum SOLS"),
    ("saros", "Saros", "Saros"),
    ("saros-dlmm", "SarosDlmm", "Saros DLMM"),
    ("scale-amm", "ScaleAmm", "Scale Amm"),
    ("sendfun-amm", "SendFunAmm", "send.fun AMM"),
    (
        "sendfun-launchpad",
        "SendFunLaunchpad",
        "send.fun Launchpad",
    ),
    ("solayer", "Solayer", "Solayer"),
    ("stabble-clmm", "StabbleClmm", "Stabble CLMM"),
    ("stabble-stable", "StabbleStableSwap", "Stabble Stable Swap"),
    (
        "stabble-weighted",
        "StabbleWeightedSwap",
        "Stabble Weighted Swap",
    ),
    ("stableswap", "Stableswap", "Stableswap"),
    ("stake-pool", "SplStakePool", "SPL Stake Pool"),
    ("stepn", "StepN", "StepN"),
    ("token-swap", "TokenSwap", "Token Swap"),
    ("trends", "Trends", "Trends"),
    ("vault-liquid", "VaultLiquidUnstake", "VaultLiquidUnstake"),
    ("virtuals", "Virtuals", "Virtuals"),
    ("voltr", "Voltr", "Voltr"),
    ("xorca", "XOrca", "XOrca"),
];

/// The folders of `venues/` that hold a crate, in the order of their
/// names, but `_template`: the module to copy, registered nowhere.
fn folders() -> Vec<String> {
    let venues = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../venues");
    let mut out: Vec<String> = std::fs::read_dir(&venues)
        .unwrap_or_else(|e| panic!("{} cannot be read: {e}", venues.display()))
        .map(|entry| entry.expect("an entry of venues/").path())
        .filter(|path| path.join("Cargo.toml").is_file())
        .map(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .expect("a folder named in text")
                .to_string()
        })
        .filter(|name| !name.starts_with('_'))
        .collect();
    out.sort();
    out
}

#[test]
fn every_folder_of_venues_is_a_public_module_with_its_label() {
    let rows: Vec<&str> = MODULES.iter().map(|(folder, _, _)| *folder).collect();
    assert_eq!(
        folders(),
        rows,
        "the folders of venues/ against this table: a module is missing from one of them"
    );
    let public = dad_modules::public();
    let found: Vec<(&str, &str)> = public
        .iter()
        .map(|m| (m.venue().info().name, m.venue().info().label))
        .collect();
    let pinned: Vec<(&str, &str)> = MODULES
        .iter()
        .map(|(_, name, label)| (*name, *label))
        .collect();
    assert_eq!(
        found, pinned,
        "public() against this table, in the order of the folders: a module left out, or a label changed"
    );
}

/// A public number is a wire identifier, not the position in the build's list.
#[test]
fn public_registry_numbers_are_unique_and_pinned() {
    let pins: Vec<(&str, u16)> = include_str!("venue-ids.txt")
        .lines()
        .map(|row| {
            let (folder, id) = row.split_once(' ').expect("folder and registry number");
            (folder, id.parse().expect("registry number as u16"))
        })
        .collect();
    let public = dad_modules::public();
    assert_eq!(pins.len(), MODULES.len());
    assert_eq!(pins.len(), public.len());
    let mut used = std::collections::BTreeSet::new();
    for ((folder, id), ((expected, name, _), module)) in
        pins.into_iter().zip(MODULES.into_iter().zip(public))
    {
        let info = module.venue().info();
        assert_eq!(folder, expected);
        assert_eq!(info.name, name);
        assert_eq!(info.id.0, id, "{folder}: the registry number is permanent");
        assert!(
            used.insert(id),
            "{folder}: registry number {id} is already used"
        );
    }
}

/// **Every spelling requests named a venue by names that venue, and no
/// other**: its label, then the other spellings a client may write in
/// `includeDex`, `excludeDex` or a step's `label`. A spelling that named
/// a venue and names none any more would make `excludeDex` let the venue
/// through.
const SPELLINGS: [(&str, &[&str]); 62] = [
    ("Aldrin", &["Aldrin"]),
    ("Scale Amm", &["Scale Amm", "ScaleAmm"]),
    ("Archer", &["Archer"]),
    ("Boop.fun", &["Boop.fun", "BoopFun", "Boop"]),
    ("Byreal", &["Byreal", "byreal"]),
    ("Crema", &["Crema"]),
    ("PancakeSwap", &["PancakeSwap", "pancakeswap"]),
    ("Stabble CLMM", &["Stabble CLMM", "StabbleClmm"]),
    ("Saros DLMM", &["Saros DLMM", "SarosDlmm"]),
    ("Meteora DLMM Pro", &["Meteora DLMM Pro", "MeteoraDlmmPro"]),
    ("Deriverse", &["Deriverse"]),
    ("FluxBeam", &["FluxBeam"]),
    ("Gavel", &["Gavel", "Plasma"]),
    ("Heaven", &["Heaven"]),
    ("JupLend AMM", &["JupLend AMM", "JupLend"]),
    ("Manifest", &["Manifest"]),
    (
        "Meteora DAMM V1",
        &[
            "MeteoraDamm",
            "MeteoraDAMM",
            "dammv1",
            "damm1",
            "meteora-damm",
            "Meteora",
        ],
    ),
    (
        "Meteora DAMM V2",
        &["MeteoraDammV2", "dammv2", "damm2", "cpamm", "cp-amm"],
    ),
    (
        "Meteora DBC",
        &[
            "MeteoraDBC",
            "dbc",
            "meteora-dynamic-bonding-curve",
            "MeteoraDynamicBondingCurve",
        ],
    ),
    ("Meteora DLMM", &["MeteoraDLMM", "dlmm"]),
    ("Moonit", &["Moonshot"]),
    ("OpenBook V2", &["OpenBook V2", "OpenBookV2"]),
    ("Orca V1", &["OrcaV1"]),
    ("Orca V2", &["OrcaV2", "orca-v2"]),
    ("Orca Whirlpool", &["Orca", "OrcaWhirlpool", "whirlpool"]),
    (
        "PumpFun",
        &[
            "Pumpfun",
            "pump",
            "pump.fun",
            "PumpFunBc",
            "pumpfun-bc",
            "Pumpfun Bonding Curve",
        ],
    ),
    (
        "PumpSwap",
        &[
            "Pumpswap",
            "pump-swap",
            "pumpamm",
            "pump-amm",
            "Pumpfun AMM",
            "Pump.fun Amm",
        ],
    ),
    ("Raydium CLMM", &["RaydiumCL", "RaydiumCLMM", "clmm"]),
    (
        "Raydium CPMM",
        &["RaydiumCPMM", "cpmm", "raydium-cp-swap", "raydiumcpswap"],
    ),
    (
        "RaydiumLaunchpad",
        &[
            "Raydium Launchpad",
            "launchpad",
            "launchlab",
            "RaydiumLaunchLab",
        ],
    ),
    (
        "Raydium AMM V4",
        &[
            "RaydiumV4",
            "RaydiumAMM",
            "raydium-v4",
            "v4",
            "ammv4",
            "Raydium",
        ],
    ),
    ("MemeFun", &["MemeFun", "memefun"]),
    ("Rise", &["Rise", "rise"]),
    ("M Swap", &["M Swap", "MSwap", "m-swap"]),
    (
        "send.fun AMM",
        &["send.fun AMM", "SendFunAmm", "sendfun-amm"],
    ),
    (
        "send.fun Launchpad",
        &[
            "send.fun Launchpad",
            "SendFunLaunchpad",
            "sendfun-launchpad",
        ],
    ),
    ("Trends", &["Trends", "trends"]),
    ("Virtuals", &["Virtuals", "virtuals"]),
    ("MetaDAO", &["MetaDAO", "metadao"]),
    ("Penguin", &["Penguin"]),
    ("Saros", &["Saros", "saros-amm"]),
    ("Token Swap", &["TokenSwap", "spl-token-swap"]),
    ("Saber", &["Saber"]),
    ("Saber (Decimals)", &["Saber (Decimals)", "SaberDecimals"]),
    (
        "Stabble Stable Swap",
        &["Stabble Stable Swap", "StabbleStableSwap"],
    ),
    (
        "Stabble Weighted Swap",
        &["Stabble Weighted Swap", "StabbleWeightedSwap"],
    ),
    ("Stableswap", &["Stableswap"]),
    ("Perena", &["Perena"]),
    ("Perena Star V2", &["Perena Star V2", "PerenaStar"]),
    ("Sanctum SOLS", &["Sanctum SOLS", "SanctumSols"]),
    ("SPL Stake Pool", &["SPL Stake Pool", "SplStakePool"]),
    ("Sanctum Single", &["Sanctum Single", "SanctumSingle"]),
    ("Sanctum Infinity", &["Sanctum Infinity", "SanctumInfinity"]),
    ("Sanctum Multi", &["Sanctum Multi", "SanctumMulti"]),
    ("Solayer", &["Solayer"]),
    ("XOrca", &["XOrca"]),
    ("VaultLiquidUnstake", &["VaultLiquidUnstake"]),
    ("Helium Network", &["Helium Network", "Helium"]),
    ("Jupiter Lend Earn", &["Jupiter Lend Earn", "JupLendEarn"]),
    ("Huma", &["Huma"]),
    ("Hylo Exchange", &["Hylo Exchange", "HyloExchange"]),
    ("Voltr", &["Voltr"]),
];

#[test]
fn every_spelling_a_venue_was_named_by_names_it_and_no_other() {
    let public = dad_modules::public();
    for (label, spellings) in SPELLINGS {
        for spelling in std::iter::once(&label).chain(spellings.iter()) {
            let named: Vec<&str> = public
                .iter()
                .map(|m| m.venue().info())
                .filter(|info| info.answers_to(spelling))
                .map(|info| info.label)
                .collect();
            assert_eq!(named, [label], "{spelling:?}");
        }
    }
}
