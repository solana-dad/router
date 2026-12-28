//! **A swap sent beside the creation of its token accounts burns within
//! the limit `dad-tx` declares for it**, on every module.
//!
//! A caller sends, beside a leg, an instruction for each token account
//! the leg needs, which creates the account if it is missing. The
//! instruction burns compute whatever it finds, and `dad-tx` counts every
//! one of them by what it meets at the account's address and by the
//! address's bump ([`dad_tx::budget::Creation`]). Here every recorded pool
//! of every module is swapped on, each way and in each mode the module
//! builds, at the smallest and the largest amount of a ladder it prices,
//! in each of the three states an account's address can be in: every
//! token account of the leg there before the swap; the ones the recorded
//! chain does not have, absent; and those with lamports at their address
//! and no account. Each swap is held to everything a swap is held to
//! ([`holds`]): it pays its quote, and it burns no more than its limit,
//! with each creation burning what `dad-tx` declares for it.
//!
//! The proofs of each module hold the swaps they run to the same; this
//! one leaves no pool, way or mode of a module out, and says how much
//! room each module's worst swap has.
//!
//! And the same swaps are sent with their limit declared from a copy of
//! the chain that is behind it, where an account was closed or lamports
//! were sent to an address since: what that costs is counted, by module.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use dad_conformance::case::cases;
use dad_conformance::pairs::held_by;
use dad_conformance::proof::{
    cases_dir, creation_model, creations_burn_to_the_unit, holds, moves_what_the_leg_says, quote,
    recorded, request, swap,
};
use dad_conformance::prove::{hex, upgraded};
use dad_conformance::{Bench, Case};
use dad_token::address::{is_token_program, SYSTEM_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::compute::{cleared_units, own_units, OWN_READ_UNITS};
use dad_tx::budget::{compute_limit, Creation, LegUnits, COMPUTE_UNITS_MOST, LOADED_BYTES_MOST};
use dad_tx::ix;
use dad_venue::{Address, Kept, LegReq, Mode, Pool, Query, Role, Side, Venue, Walk};
use solana_account::Account as Stored;

/// Measured headroom, not the limit the module declares. The bench holds
/// each executable to its hash, from the case or the proof's replacement.
struct PerenaHeadroom {
    normal: [(u64, u64); 3],
    stale: [u64; 3],
    costliest: i64,
}

fn perena_headroom() -> PerenaHeadroom {
    let program = dad_venue_perena::MODULE.info().program;
    let cases = cases(&cases_dir(), "perena-").expect("read retained Perena cases");
    let mut builds = cases
        .iter()
        .map(|(_, case)| upgraded(&program).unwrap_or(case.programs[&program].sha256));
    let build = builds.next().expect("retained Perena cases");
    assert!(builds.all(|other| other == build), "mixed Perena builds");
    match hex(&build).as_str() {
        "177325c4ccc46e85c4584a10d6c7a7d15fd83d9f5949bbe554e45570227e8775" => PerenaHeadroom {
            normal: [(74_856, 301), (79_076, 294), (79_907, 293)],
            stale: [59_282, 56_201, 73_515],
            costliest: 33_208,
        },
        "ccdc8e3a922f565330c5e5f3e2f5bd36646e41acc18dfae8dd5cc7c1f7584a07" => PerenaHeadroom {
            normal: [(97_280, 391), (101_342, 377), (101_958, 374)],
            stale: [81_500, 78_419, 95_939],
            costliest: 55_632,
        },
        hash => panic!("no compute headroom snapshot for Perena executable {hash}"),
    }
}

/// The modules, each under the name of its folder in `venues/`, which is
/// what its cases' names start with.
fn modules() -> Vec<(&'static str, &'static dyn Venue)> {
    vec![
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
        ("raydium-v4", &dad_venue_raydium_v4::MODULE),
        ("rise", &dad_venue_rise::MODULE),
        ("saber", &dad_venue_saber::MODULE),
        ("sanctum-infinity", &dad_venue_sanctum_infinity::MODULE),
        ("sanctum-multi", &dad_venue_sanctum_multi::MODULE),
        ("sanctum-single", &dad_venue_sanctum_single::MODULE),
        ("sanctum-sols", &dad_venue_sanctum_sols::MODULE),
        ("saros", &dad_venue_saros::MODULE),
        ("saros-dlmm", &dad_venue_saros_dlmm::MODULE),
        ("scale-amm", &dad_venue_scale_amm::MODULE),
        ("sendfun-amm", &dad_venue_sendfun_amm::MODULE),
        ("sendfun-launchpad", &dad_venue_sendfun_launchpad::MODULE),
        ("solayer", &dad_venue_solayer::MODULE),
        ("stabble-clmm", &dad_venue_stabble_clmm::MODULE),
        ("stabble-stable", &dad_venue_stabble_stable::MODULE),
        ("stabble-weighted", &dad_venue_stabble_weighted::MODULE),
        ("stableswap", &dad_venue_stableswap::MODULE),
        ("stake-pool", &dad_venue_stake_pool::MODULE),
        ("stepn", &dad_venue_stepn::MODULE),
        ("token-swap", &dad_venue_token_swap::MODULE),
        ("trends", &dad_venue_trends::MODULE),
        ("vault-liquid", &dad_venue_vault_liquid::MODULE),
        ("virtuals", &dad_venue_virtuals::MODULE),
        ("voltr", &dad_venue_voltr::MODULE),
        ("xorca", &dad_venue_xorca::MODULE),
    ]
}

/// The amounts a pool is asked for, each way.
const LADDER: [u64; 6] = [
    1_000,
    1_000_000,
    10_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
];

/// The lamports an address is given where the proof wants lamports there
/// and no account: the rent of an account with no data at the bench's
/// rate, which is the least the chain lets anybody send to an address
/// that has none, and short of the rent of any token account. 890,880 at
/// the rate most cases were recorded at, less at the lower rate mainnet
/// has charged since.
fn lamports_sent(bench: &Bench) -> u64 {
    bench.svm.minimum_balance_for_rent_exemption(0)
}

/// The pools of a case: every account the module calls a pool, opened
/// from its address, or from the mint whose pool it is where the account
/// does not name its mint; and one a pair, where the account trades more
/// than one.
fn pools(venue: &dyn Venue, case: &Case, bench: &Bench) -> Vec<Arc<dyn Pool>> {
    let info = venue.info();
    let mut found = Vec::new();
    for (key, account) in &case.accounts {
        if info.role(&account.owner, &account.data) != Some(Role::Pool) {
            continue;
        }
        for own in held_by(venue, case, key) {
            let from_a_mint = case
                .accounts
                .keys()
                .flat_map(|mint| venue.derive(mint))
                .filter(|candidate| candidate.pool == *key);
            let pool = std::iter::once(own)
                .chain(from_a_mint)
                .find_map(|candidate| venue.open(&candidate, &bench.chain()).ok())
                .unwrap_or_else(|| panic!("{key}: a pool that does not open"));
            found.push(pool);
        }
    }
    found
}

/// The state the leg's token accounts are in before the swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Before {
    /// Every one of them there.
    There,
    /// As the recorded chain has them: the ones the wallet never had,
    /// absent.
    Absent,
    /// The absent ones with lamports at their address, and no account.
    Lamports,
}

/// What the swaps of one module, in one state, came to.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Seen {
    /// The swaps that ran, all held.
    swaps: u32,
    /// The creations they carried: that found their account, that
    /// created it, that created it at an address with lamports.
    found: u32,
    made: u32,
    funded: u32,
    /// The least room a swap had under its limit, as a caller sends it,
    /// in units and in thousandths of the limit.
    least_room: Option<(u64, u64)>,
    /// The furthest a leg's own instructions burnt over what the leg
    /// declares, in thousandths.
    furthest_over: u64,
}

/// The requests a pool is swapped on for `input` in `mode`, each with the
/// amount it asks and the output its quote pays: the smallest and the
/// largest amount of the ladder the pool prices, and, with the output
/// pinned, half of what each of those two swaps pays. None where the
/// module prices no such swap.
///
/// With the input pinned, the request's least output is an atom under
/// the quote: a module whose venue's program checks the minimum against
/// a release that can exceed what reaches the trader writes it that much
/// higher ([`LegReq::min_out`]), and a request for the quote itself is
/// one its program may refuse. The swap is held to pay the quote. A leg
/// whose program pins the output though its input was given
/// ([`Pool::keeps_input`]) buys what the request says: it is asked for the
/// quote itself.
fn requests(
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    mode: Mode,
) -> Vec<(LegReq, u64, u64)> {
    if mode == Mode::ExactOut && !pool.quotes_exact_out(input) {
        return Vec::new();
    }
    let priced: Vec<(u64, u64)> = LADDER
        .into_iter()
        .filter_map(|amount| {
            let paid = quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST).ok()?;
            Some((amount, paid.amount))
        })
        .collect();
    let (chain, clock) = (bench.chain(), bench.clock());
    let pinned = |amount| {
        let query = Query {
            accounts: &chain,
            clock: &clock,
            input: *input,
            amount,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        };
        pool.info().pins(&pool.pair(), input) && pool.keeps_input(&query) != Kept::Nothing
    };
    let mut ends: Vec<(u64, u64)> = priced
        .first()
        .into_iter()
        .chain(priced.last())
        .copied()
        .collect();
    ends.dedup();
    ends.into_iter()
        .filter_map(|(amount, paid)| {
            let asked = match mode {
                Mode::ExactIn => amount,
                Mode::ExactOut => (paid / 2).max(1),
            };
            let quoted = quote(bench, pool, input, asked, mode, Walk::WIDEST).ok()?;
            let (amount_in, pays, least) = match mode {
                Mode::ExactIn => {
                    let under = u64::from(!pinned(asked));
                    (asked, quoted.amount, quoted.amount.saturating_sub(under))
                }
                Mode::ExactOut => (quoted.amount, asked, asked),
            };
            let mut req = request(bench, pool, input, amount_in, least, mode);
            req.walk_steps = quoted.walk_steps;
            Some((req, asked, pays))
        })
        .collect()
}

/// **Every module, every recorded pool, each way and in each mode, with
/// the leg's token accounts there, absent and with lamports at their
/// address**: the swap pays its quote and is held to everything a swap is
/// held to, the limit `dad-tx` declares for the transaction among it.
#[test]
fn a_swap_beside_the_creation_of_its_token_accounts_is_within_its_limit() {
    let mut seen: BTreeMap<(&'static str, Before), Seen> = BTreeMap::new();
    // What a module builds no swap for, or prices none of: counted.
    let mut not_swapped: BTreeMap<&'static str, u32> = BTreeMap::new();
    let mut past_a_transaction: BTreeMap<&'static str, u32> = BTreeMap::new();
    let mut cases_held: BTreeMap<&'static str, u32> = BTreeMap::new();
    // The least a leg of each module declared.
    let mut least_declared: BTreeMap<&'static str, u32> = BTreeMap::new();
    for (module, venue) in modules() {
        for (name, case, fresh) in recorded(&format!("{module}-")) {
            *cases_held.entry(module).or_default() += 1;
            for pool in pools(venue, &case, &fresh) {
                let pair = pool.pair();
                for (input, mode) in [
                    (pair.quote.mint, Mode::ExactIn),
                    (pair.base.mint, Mode::ExactIn),
                    (pair.quote.mint, Mode::ExactOut),
                    (pair.base.mint, Mode::ExactOut),
                ] {
                    let requests = requests(&fresh, &*pool, &input, mode);
                    if requests.is_empty() {
                        *not_swapped.entry(module).or_default() += 1;
                    }
                    for (req, asked, pays) in requests {
                        for before in [Before::There, Before::Absent, Before::Lamports] {
                            let what = format!("{name}: {asked} of {input}, {mode:?}, {before:?}");
                            let mut bench = fresh.clone();
                            prepare(&mut bench, &*pool, &req, before, &what);
                            let sent = swap(&mut bench, &*pool, &req)
                                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                            // A walk of more turns than `dad-tx` lets
                            // through is refused before it is sent.
                            let Ok(limit) = sent.limit(&*pool, &req) else {
                                *past_a_transaction.entry(module).or_default() += 1;
                                continue;
                            };
                            let ran = sent.ran().unwrap_or_else(|why| panic!("{what}: {why}"));
                            holds(&bench, &case, &*pool, &req, &ran, (req.amount_in, pays))
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            // What the module quoted, or the output it
                            // pinned, reached the trader: in lamports,
                            // where the output is native, by what a swap
                            // is held to above.
                            if !pair.side(&req.output).unwrap().native {
                                assert_eq!(
                                    ran.outcome.token_delta(&ran.leg.destination),
                                    i128::from(pays),
                                    "{what}: received"
                                );
                            }
                            // The state is the one the proof is of.
                            let kinds = kinds(&ran.creations);
                            match before {
                                Before::There => assert_eq!((kinds.1, kinds.2), (0, 0), "{what}"),
                                Before::Absent => assert_eq!(kinds.2, 0, "{what}"),
                                Before::Lamports => assert_eq!(kinds.1, 0, "{what}"),
                            }
                            let least = least_declared.entry(module).or_insert(u32::MAX);
                            *least = (*least).min(ran.leg.compute_units);
                            let entry = seen.entry((module, before)).or_default();
                            entry.swaps += 1;
                            entry.found += kinds.0;
                            entry.made += kinds.1;
                            entry.funded += kinds.2;
                            let burnt = ran.outcome.compute_units + 300;
                            let room = u64::from(limit) - burnt;
                            let room = (room, room * 1_000 / u64::from(limit));
                            if entry.least_room.is_none_or(|least| room.1 < least.1) {
                                entry.least_room = Some(room);
                                println!(
                                    "{what}: the least room so far: burnt {burnt} of {limit}, leg \
                                     declared {} and burnt {}, creations {:?} burnt {:?}",
                                    ran.leg.compute_units,
                                    ran.leg_units(),
                                    ran.creations,
                                    ran.creation_units().unwrap()
                                );
                            }
                            entry.furthest_over =
                                entry.furthest_over.max(ran.over_declared_permille());
                        }
                    }
                }
            }
        }
    }
    for ((module, before), seen) in &seen {
        println!("{module}, {before:?}: {seen:?}");
    }
    println!("not swapped: {not_swapped:?}; past a transaction: {past_a_transaction:?}");
    println!("the least a leg of each module declared in the proof: {least_declared:?}");
    // Every case of every module, and the ways and modes a module builds
    // no swap for or prices none of: a pinned output where the venue has
    // none or the module does not price it, a curve that sold its last
    // token, a pool that is not open, one of one atom a side, a depeg
    // pool whose cached price has expired.
    assert_eq!(
        cases_held.into_iter().collect::<Vec<_>>(),
        [
            ("add-decimals", 4),
            ("aldrin", 5),
            ("archer", 1),
            ("bankineco", 4),
            ("bonkswap", 4),
            ("boop-fun", 5),
            ("byreal", 2),
            ("crema", 6),
            ("deriverse", 1),
            ("dexlab", 9),
            ("dlmm-pro", 9),
            ("fluxbeam", 11),
            ("gavel", 6),
            ("guacswap", 3),
            ("heaven", 5),
            ("helium", 2),
            ("huma", 2),
            ("hylo-exchange", 6),
            ("jup-earn", 7),
            ("juplend", 4),
            ("m-swap", 1),
            ("manifest", 3),
            ("memefun", 4),
            ("metadao", 5),
            ("meteora-damm-v1", 7),
            ("meteora-damm-v2", 16),
            ("meteora-dbc", 18),
            ("meteora-dlmm", 15),
            ("moonit", 9),
            ("omnipair", 7),
            ("openbook-v2", 5),
            ("orca-v1", 4),
            ("orca-v2", 7),
            ("orca-whirlpool", 10),
            ("pancakeswap", 3),
            ("penguin", 4),
            ("perena", 6),
            ("pumpfun", 12),
            ("pumpswap", 14),
            ("raydium-clmm", 5),
            ("raydium-cpmm", 26),
            ("raydium-launchlab", 11),
            ("raydium-v4", 9),
            ("rise", 7),
            ("saber", 7),
            ("sanctum-infinity", 7),
            ("sanctum-multi", 2),
            ("sanctum-single", 4),
            ("sanctum-sols", 2),
            ("saros", 5),
            ("saros-dlmm", 7),
            ("scale-amm", 5),
            ("sendfun-amm", 2),
            ("sendfun-launchpad", 3),
            ("solayer", 5),
            ("stabble-clmm", 5),
            ("stabble-stable", 10),
            ("stabble-weighted", 11),
            ("stableswap", 6),
            ("stake-pool", 5),
            ("stepn", 4),
            ("token-swap", 6),
            ("trends", 4),
            ("vault-liquid", 5),
            ("virtuals", 5),
            ("voltr", 7),
            ("xorca", 1),
        ]
    );
    assert_eq!(
        not_swapped.into_iter().collect::<Vec<_>>(),
        [
            ("add-decimals", 8),
            ("aldrin", 12),
            ("archer", 2),
            ("bankineco", 8),
            ("bonkswap", 10),
            ("boop-fun", 13),
            ("crema", 2),
            ("deriverse", 2),
            ("dexlab", 21),
            ("dlmm-pro", 20),
            ("fluxbeam", 26),
            ("gavel", 4),
            ("guacswap", 6),
            ("heaven", 10),
            ("helium", 6),
            ("huma", 4),
            ("hylo-exchange", 33),
            ("jup-earn", 7),
            ("manifest", 6),
            ("memefun", 9),
            ("metadao", 12),
            ("meteora-damm-v1", 14),
            ("meteora-dbc", 22),
            ("meteora-dlmm", 4),
            ("moonit", 12),
            ("omnipair", 14),
            ("openbook-v2", 11),
            ("orca-v1", 10),
            ("orca-v2", 16),
            ("pancakeswap", 1),
            ("penguin", 10),
            ("perena", 2),
            ("pumpfun", 19),
            ("pumpswap", 18),
            ("raydium-clmm", 3),
            ("raydium-cpmm", 2),
            ("raydium-launchlab", 14),
            ("raydium-v4", 12),
            ("rise", 14),
            ("saber", 18),
            ("sanctum-infinity", 8),
            ("sanctum-multi", 5),
            ("sanctum-single", 13),
            ("sanctum-sols", 4),
            ("saros", 12),
            ("saros-dlmm", 8),
            ("scale-amm", 14),
            ("sendfun-amm", 4),
            ("sendfun-launchpad", 7),
            ("solayer", 10),
            ("stabble-clmm", 4),
            ("stabble-stable", 62),
            ("stabble-weighted", 58),
            ("stableswap", 14),
            ("stake-pool", 10),
            ("stepn", 8),
            ("token-swap", 16),
            ("trends", 11),
            ("vault-liquid", 17),
            ("virtuals", 11),
            ("voltr", 16),
            ("xorca", 3),
        ],
        "the ways and modes with no swap"
    );
    // The walks of more turns than `dad-tx` lets through, on the dense
    // pools: refused before they are sent, in each of the three states.
    assert_eq!(
        past_a_transaction.into_iter().collect::<Vec<_>>(),
        [
            ("meteora-dlmm", 18),
            ("orca-whirlpool", 3),
            ("pancakeswap", 6),
            ("raydium-clmm", 6),
        ]
    );
    // The least a leg of each module declared in the proof: the
    // smallest margin a transaction has is the fifth of the least a leg
    // declares, sent alone.
    assert_eq!(
        least_declared.into_iter().collect::<Vec<_>>(),
        [
            ("add-decimals", 17_000),
            ("aldrin", 66_000),
            ("archer", 40_000),
            ("bankineco", 40_000),
            ("bonkswap", 51_000),
            ("boop-fun", 31_500),
            ("byreal", 81_066),
            ("crema", 125_000),
            ("deriverse", 43_700),
            ("dexlab", 100_000),
            ("dlmm-pro", 44_000),
            ("fluxbeam", 100_000),
            ("gavel", 20_000),
            ("guacswap", 71_000),
            ("heaven", 43_070),
            ("helium", 166_000),
            ("huma", 52_000),
            ("hylo-exchange", 74_000),
            ("jup-earn", 90_000),
            ("juplend", 260_000),
            ("m-swap", 175_000),
            ("manifest", 16_000),
            ("memefun", 29_500),
            ("metadao", 42_200),
            ("meteora-damm-v1", 86_000),
            ("meteora-damm-v2", 16_425),
            ("meteora-dbc", 32_055),
            ("meteora-dlmm", 37_300),
            ("moonit", 33_000),
            ("omnipair", 100_000),
            ("openbook-v2", 40_000),
            ("orca-v1", 21_000),
            ("orca-v2", 59_000),
            ("orca-whirlpool", 27_145),
            ("pancakeswap", 90_569),
            ("penguin", 66_000),
            ("perena", 198_000),
            ("pumpfun", 62_528),
            ("pumpswap", 66_856),
            ("raydium-clmm", 58_059),
            ("raydium-cpmm", 25_500),
            ("raydium-launchlab", 51_065),
            ("raydium-v4", 20_000),
            ("rise", 95_000),
            ("saber", 43_600),
            ("sanctum-infinity", 26_000),
            ("sanctum-multi", 20_000),
            ("sanctum-single", 20_000),
            ("sanctum-sols", 3_900),
            ("saros", 48_000),
            ("saros-dlmm", 47_000),
            ("scale-amm", 56_400),
            ("sendfun-amm", 12_500),
            ("sendfun-launchpad", 11_700),
            ("solayer", 37_400),
            ("stabble-clmm", 113_559),
            ("stabble-stable", 98_000),
            ("stabble-weighted", 58_000),
            ("stableswap", 38_000),
            ("stake-pool", 20_000),
            ("stepn", 60_000),
            ("token-swap", 66_000),
            ("trends", 41_000),
            ("vault-liquid", 70_000),
            ("virtuals", 26_400),
            ("voltr", 66_000),
            ("xorca", 8_000),
        ],
        "the least a leg of each module declared in the proof"
    );
    // What ran, all of it held: the swaps, the creations they carried by
    // what each met, and the least room a swap of the module had under
    // its limit, in units and in thousandths of the limit. The margin
    // `dad-tx` adds is a sixth of a limit, 166 thousandths: what is over
    // that is what the leg's own number declares over what it burnt.
    let room = |units: u64, permille: u64| Some((units, permille));
    let seen: Vec<_> = seen
        .into_iter()
        .map(|((module, before), seen)| {
            (
                module,
                before,
                (seen.swaps, seen.found, seen.made, seen.funded),
                seen.least_room,
                seen.furthest_over,
            )
        })
        .collect();
    let PerenaHeadroom {
        normal: [there, absent, lamports],
        ..
    } = perena_headroom();
    assert_eq!(
        seen,
        [
            (
                "add-decimals",
                Before::There,
                (16, 32, 0, 0),
                room(9_552, 237),
                0
            ),
            (
                "add-decimals",
                Before::Absent,
                (16, 16, 16, 0),
                room(11_292, 221),
                0
            ),
            (
                "add-decimals",
                Before::Lamports,
                (16, 16, 0, 16),
                room(11_908, 217),
                0
            ),
            (
                "aldrin",
                Before::There,
                (16, 32, 0, 0),
                room(28_433, 292),
                0
            ),
            (
                "aldrin",
                Before::Absent,
                (16, 16, 16, 0),
                room(30_171, 279),
                0
            ),
            (
                "aldrin",
                Before::Lamports,
                (16, 16, 0, 16),
                room(30_787, 275),
                0
            ),
            ("archer", Before::There, (4, 8, 0, 0), room(25_786, 390), 0),
            ("archer", Before::Absent, (4, 4, 4, 0), room(27_529, 358), 0),
            (
                "archer",
                Before::Lamports,
                (4, 4, 0, 4),
                room(28_145, 349),
                0
            ),
            (
                "bankineco",
                Before::There,
                (16, 32, 0, 0),
                room(26_563, 324),
                0
            ),
            (
                "bankineco",
                Before::Absent,
                (16, 16, 16, 0),
                room(28_303, 305),
                0
            ),
            (
                "bankineco",
                Before::Lamports,
                (16, 16, 0, 16),
                room(28_919, 300),
                0
            ),
            (
                "bonkswap",
                Before::There,
                (12, 24, 0, 0),
                room(21_215, 168),
                0
            ),
            (
                "bonkswap",
                Before::Absent,
                (12, 12, 12, 0),
                room(22_953, 167),
                0
            ),
            (
                "bonkswap",
                Before::Lamports,
                (12, 12, 0, 12),
                room(23_569, 167),
                0
            ),
            (
                "boop-fun",
                Before::There,
                (14, 14, 0, 0),
                room(8_080, 186),
                0
            ),
            (
                "boop-fun",
                Before::Absent,
                (14, 6, 8, 0),
                room(8_080, 186),
                0
            ),
            (
                "boop-fun",
                Before::Lamports,
                (14, 6, 0, 8),
                room(8_080, 186),
                0
            ),
            (
                "byreal",
                Before::There,
                (16, 32, 0, 0),
                room(35_041, 298),
                0
            ),
            (
                "byreal",
                Before::Absent,
                (16, 16, 16, 0),
                room(36_779, 287),
                0
            ),
            (
                "byreal",
                Before::Lamports,
                (16, 16, 0, 16),
                room(37_395, 283),
                0
            ),
            ("crema", Before::There, (42, 84, 0, 0), room(51_397, 316), 0),
            (
                "crema",
                Before::Absent,
                (42, 42, 42, 0),
                room(53_135, 306),
                0
            ),
            (
                "crema",
                Before::Lamports,
                (42, 42, 0, 42),
                room(53_751, 303),
                0
            ),
            (
                "deriverse",
                Before::There,
                (4, 8, 0, 0),
                room(18_878, 194),
                0
            ),
            (
                "deriverse",
                Before::Absent,
                (4, 4, 4, 0),
                room(20_616, 191),
                0
            ),
            (
                "deriverse",
                Before::Lamports,
                (4, 4, 0, 4),
                room(21_232, 190),
                0
            ),
            (
                "dexlab",
                Before::There,
                (30, 60, 0, 0),
                room(48_779, 367),
                0
            ),
            (
                "dexlab",
                Before::Absent,
                (30, 30, 30, 0),
                room(54_566, 357),
                0
            ),
            (
                "dexlab",
                Before::Lamports,
                (30, 30, 0, 30),
                room(55_182, 353),
                0
            ),
            (
                "dlmm-pro",
                Before::There,
                (31, 62, 0, 0),
                room(23_974, 310),
                0
            ),
            (
                "dlmm-pro",
                Before::Absent,
                (31, 31, 31, 0),
                room(24_816, 297),
                0
            ),
            (
                "dlmm-pro",
                Before::Lamports,
                (31, 31, 0, 31),
                room(25_432, 291),
                0
            ),
            (
                "fluxbeam",
                Before::There,
                (36, 72, 0, 0),
                room(46_040, 329),
                0
            ),
            (
                "fluxbeam",
                Before::Absent,
                (36, 36, 36, 0),
                room(52_172, 326),
                0
            ),
            (
                "fluxbeam",
                Before::Lamports,
                (36, 36, 0, 36),
                room(52_788, 323),
                0
            ),
            ("gavel", Before::There, (40, 80, 0, 0), room(8_434, 200), 0),
            (
                "gavel",
                Before::Absent,
                (40, 40, 40, 0),
                room(10_172, 192),
                0
            ),
            (
                "gavel",
                Before::Lamports,
                (40, 40, 0, 40),
                room(10_788, 190),
                0
            ),
            (
                "guacswap",
                Before::There,
                (12, 24, 0, 0),
                room(18_736, 169),
                0
            ),
            (
                "guacswap",
                Before::Absent,
                (12, 12, 12, 0),
                room(20_479, 168),
                0
            ),
            (
                "guacswap",
                Before::Lamports,
                (12, 12, 0, 12),
                room(21_095, 168),
                0
            ),
            (
                "heaven",
                Before::There,
                (20, 40, 0, 0),
                room(21_923, 239),
                0
            ),
            (
                "heaven",
                Before::Absent,
                (20, 20, 20, 0),
                room(22_170, 232),
                0
            ),
            (
                "heaven",
                Before::Lamports,
                (20, 20, 0, 20),
                room(22_786, 229),
                0
            ),
            ("helium", Before::There, (4, 8, 0, 0), room(78_994, 366), 0),
            ("helium", Before::Absent, (4, 4, 4, 0), room(80_732, 356), 0),
            (
                "helium",
                Before::Lamports,
                (4, 4, 0, 4),
                room(80_123, 353),
                0
            ),
            ("huma", Before::There, (8, 20, 0, 0), room(22_251, 282), 0),
            ("huma", Before::Absent, (8, 12, 8, 0), room(23_991, 268), 0),
            (
                "huma",
                Before::Lamports,
                (8, 12, 0, 8),
                room(24_607, 264),
                0
            ),
            (
                "hylo-exchange",
                Before::There,
                (22, 44, 0, 0),
                room(32_610, 300),
                0
            ),
            (
                "hylo-exchange",
                Before::Absent,
                (22, 22, 22, 0),
                room(34_350, 287),
                0
            ),
            (
                "hylo-exchange",
                Before::Lamports,
                (22, 22, 0, 22),
                room(34_966, 283),
                0
            ),
            (
                "jup-earn",
                Before::There,
                (42, 84, 0, 0),
                room(39_344, 316),
                0
            ),
            (
                "jup-earn",
                Before::Absent,
                (42, 42, 42, 0),
                room(43_061, 298),
                0
            ),
            (
                "jup-earn",
                Before::Lamports,
                (42, 42, 0, 42),
                room(43_677, 295),
                0
            ),
            (
                "juplend",
                Before::There,
                (24, 48, 0, 0),
                room(101_832, 315),
                0
            ),
            (
                "juplend",
                Before::Absent,
                (24, 24, 24, 0),
                room(103_570, 310),
                0
            ),
            (
                "juplend",
                Before::Lamports,
                (24, 24, 0, 24),
                room(104_186, 308),
                0
            ),
            (
                "m-swap",
                Before::There,
                (80, 160, 0, 0),
                room(68_657, 303),
                0
            ),
            (
                "m-swap",
                Before::Absent,
                (80, 80, 80, 0),
                room(73_488, 298),
                0
            ),
            (
                "m-swap",
                Before::Lamports,
                (80, 80, 0, 80),
                room(74_104, 296),
                0
            ),
            (
                "manifest",
                Before::There,
                (12, 24, 0, 0),
                room(12_578, 272),
                0
            ),
            (
                "manifest",
                Before::Absent,
                (12, 12, 12, 0),
                room(14_321, 251),
                0
            ),
            (
                "manifest",
                Before::Lamports,
                (12, 12, 0, 12),
                room(14_937, 245),
                0
            ),
            (
                "memefun",
                Before::There,
                (14, 28, 0, 0),
                room(10_322, 186),
                0
            ),
            (
                "memefun",
                Before::Absent,
                (14, 14, 14, 0),
                room(12_065, 182),
                0
            ),
            (
                "memefun",
                Before::Lamports,
                (14, 14, 0, 14),
                room(12_681, 181),
                0
            ),
            (
                "metadao",
                Before::There,
                (16, 32, 0, 0),
                room(12_471, 176),
                0
            ),
            (
                "metadao",
                Before::Absent,
                (16, 16, 16, 0),
                room(14_209, 174),
                0
            ),
            (
                "metadao",
                Before::Lamports,
                (16, 16, 0, 16),
                room(14_825, 174),
                0
            ),
            (
                "meteora-damm-v1",
                Before::There,
                (28, 56, 0, 0),
                room(36_266, 282),
                0
            ),
            (
                "meteora-damm-v1",
                Before::Absent,
                (28, 28, 28, 0),
                room(38_004, 272),
                0
            ),
            (
                "meteora-damm-v1",
                Before::Lamports,
                (28, 28, 0, 28),
                room(38_620, 270),
                0
            ),
            (
                "meteora-damm-v2",
                Before::There,
                (128, 256, 0, 0),
                room(11_828, 243),
                0
            ),
            (
                "meteora-damm-v2",
                Before::Absent,
                (128, 128, 128, 0),
                room(13_566, 228),
                0
            ),
            (
                "meteora-damm-v2",
                Before::Lamports,
                (128, 128, 0, 128),
                room(14_182, 224),
                0
            ),
            (
                "meteora-dbc",
                Before::There,
                (100, 200, 0, 0),
                room(8_796, 166),
                0
            ),
            (
                "meteora-dbc",
                Before::Absent,
                (100, 100, 100, 0),
                room(10_534, 165),
                0
            ),
            (
                "meteora-dbc",
                Before::Lamports,
                (100, 100, 0, 100),
                room(11_150, 165),
                0
            ),
            (
                "meteora-dlmm",
                Before::There,
                (106, 212, 0, 0),
                room(15_008, 198),
                0
            ),
            (
                "meteora-dlmm",
                Before::Absent,
                (106, 106, 106, 0),
                room(17_014, 195),
                0
            ),
            (
                "meteora-dlmm",
                Before::Lamports,
                (106, 106, 0, 106),
                room(17_630, 194),
                0
            ),
            (
                "moonit",
                Before::There,
                (48, 48, 0, 0),
                room(13_171, 201),
                0
            ),
            (
                "moonit",
                Before::Absent,
                (48, 24, 24, 0),
                room(14_909, 195),
                0
            ),
            (
                "moonit",
                Before::Lamports,
                (48, 24, 0, 24),
                room(15_525, 194),
                0
            ),
            (
                "omnipair",
                Before::There,
                (28, 56, 0, 0),
                room(34_840, 266),
                0
            ),
            (
                "omnipair",
                Before::Absent,
                (28, 28, 28, 0),
                room(36_578, 258),
                0
            ),
            (
                "omnipair",
                Before::Lamports,
                (28, 28, 0, 28),
                room(37_194, 255),
                0
            ),
            (
                "openbook-v2",
                Before::There,
                (18, 36, 0, 0),
                room(19_897, 301),
                0
            ),
            (
                "openbook-v2",
                Before::Absent,
                (18, 18, 18, 0),
                room(21_635, 281),
                0
            ),
            (
                "openbook-v2",
                Before::Lamports,
                (18, 18, 0, 18),
                room(22_251, 276),
                0
            ),
            (
                "orca-v1",
                Before::There,
                (12, 24, 0, 0),
                room(11_143, 257),
                0
            ),
            (
                "orca-v1",
                Before::Absent,
                (12, 12, 12, 0),
                room(12_886, 238),
                0
            ),
            (
                "orca-v1",
                Before::Lamports,
                (12, 12, 0, 12),
                room(13_502, 233),
                0
            ),
            (
                "orca-v2",
                Before::There,
                (24, 48, 0, 0),
                room(24_690, 277),
                0
            ),
            (
                "orca-v2",
                Before::Absent,
                (24, 24, 24, 0),
                room(26_433, 265),
                0
            ),
            (
                "orca-v2",
                Before::Lamports,
                (24, 24, 0, 24),
                room(27_049, 261),
                0
            ),
            (
                "orca-whirlpool",
                Before::There,
                (79, 158, 0, 0),
                room(70_814, 196),
                0
            ),
            (
                "orca-whirlpool",
                Before::Absent,
                (79, 79, 79, 0),
                room(15_388, 193),
                0
            ),
            (
                "orca-whirlpool",
                Before::Lamports,
                (79, 79, 0, 79),
                room(16_004, 192),
                0
            ),
            (
                "pancakeswap",
                Before::There,
                (20, 40, 0, 0),
                room(187_570, 318),
                0
            ),
            (
                "pancakeswap",
                Before::Absent,
                (20, 20, 20, 0),
                room(189_308, 315),
                0
            ),
            (
                "pancakeswap",
                Before::Lamports,
                (20, 20, 0, 20),
                room(189_924, 314),
                0
            ),
            (
                "penguin",
                Before::There,
                (12, 24, 0, 0),
                room(27_344, 281),
                0
            ),
            (
                "penguin",
                Before::Absent,
                (12, 12, 12, 0),
                room(29_087, 269),
                0
            ),
            (
                "penguin",
                Before::Lamports,
                (12, 12, 0, 12),
                room(29_703, 265),
                0
            ),
            ("perena", Before::There, (56, 112, 0, 0), Some(there), 0),
            ("perena", Before::Absent, (56, 56, 56, 0), Some(absent), 0),
            (
                "perena",
                Before::Lamports,
                (56, 56, 0, 56),
                Some(lamports),
                0
            ),
            (
                "pumpfun",
                Before::There,
                (58, 98, 0, 0),
                room(23_857, 170),
                0
            ),
            (
                "pumpfun",
                Before::Absent,
                (58, 50, 48, 0),
                room(21_594, 172),
                0
            ),
            (
                "pumpfun",
                Before::Lamports,
                (58, 50, 0, 48),
                room(21_594, 172),
                0
            ),
            (
                "pumpswap",
                Before::There,
                (76, 234, 0, 0),
                room(41_264, 174),
                0
            ),
            (
                "pumpswap",
                Before::Absent,
                (76, 130, 104, 0),
                room(43_793, 174),
                0
            ),
            (
                "pumpswap",
                Before::Lamports,
                (76, 130, 0, 104),
                room(45_025, 174),
                0
            ),
            (
                "raydium-clmm",
                Before::There,
                (32, 64, 0, 0),
                room(17_310, 197),
                0
            ),
            (
                "raydium-clmm",
                Before::Absent,
                (32, 32, 32, 0),
                room(19_047, 193),
                0
            ),
            (
                "raydium-clmm",
                Before::Lamports,
                (32, 32, 0, 32),
                room(19_664, 192),
                0
            ),
            (
                "raydium-cpmm",
                Before::There,
                (204, 408, 0, 0),
                room(8_196, 168),
                0
            ),
            (
                "raydium-cpmm",
                Before::Absent,
                (204, 204, 204, 0),
                room(9_964, 167),
                0
            ),
            (
                "raydium-cpmm",
                Before::Lamports,
                (204, 204, 0, 204),
                room(10_580, 167),
                0
            ),
            (
                "raydium-launchlab",
                Before::There,
                (60, 120, 0, 0),
                room(23_444, 266),
                0
            ),
            (
                "raydium-launchlab",
                Before::Absent,
                (60, 60, 60, 0),
                room(25_182, 254),
                0
            ),
            (
                "raydium-launchlab",
                Before::Lamports,
                (60, 60, 0, 60),
                room(25_798, 251),
                0
            ),
            (
                "raydium-v4",
                Before::There,
                (48, 96, 0, 0),
                room(12_939, 236),
                0
            ),
            (
                "raydium-v4",
                Before::Absent,
                (48, 48, 48, 0),
                room(14_677, 224),
                0
            ),
            (
                "raydium-v4",
                Before::Lamports,
                (48, 48, 0, 48),
                room(15_293, 221),
                0
            ),
            ("rise", Before::There, (27, 54, 0, 0), room(59_067, 185), 0),
            (
                "rise",
                Before::Absent,
                (27, 27, 27, 0),
                room(60_810, 184),
                0
            ),
            (
                "rise",
                Before::Lamports,
                (27, 27, 0, 27),
                room(61_426, 184),
                0
            ),
            ("saber", Before::There, (20, 40, 0, 0), room(21_146, 334), 0),
            (
                "saber",
                Before::Absent,
                (20, 20, 20, 0),
                room(22_926, 309),
                0
            ),
            (
                "saber",
                Before::Lamports,
                (20, 20, 0, 20),
                room(23_500, 302),
                0
            ),
            (
                "sanctum-infinity",
                Before::There,
                (40, 80, 0, 0),
                room(13_080, 265),
                0
            ),
            (
                "sanctum-infinity",
                Before::Absent,
                (40, 40, 40, 0),
                room(14_823, 246),
                0
            ),
            (
                "sanctum-infinity",
                Before::Lamports,
                (40, 40, 0, 40),
                room(15_439, 242),
                0
            ),
            (
                "sanctum-multi",
                Before::There,
                (6, 6, 0, 0),
                room(11_363, 305),
                0
            ),
            (
                "sanctum-multi",
                Before::Absent,
                (6, 2, 4, 0),
                room(11_363, 305),
                0
            ),
            (
                "sanctum-multi",
                Before::Lamports,
                (6, 2, 0, 4),
                room(13_603, 297),
                0
            ),
            (
                "sanctum-single",
                Before::There,
                (6, 6, 0, 0),
                room(11_733, 300),
                0
            ),
            (
                "sanctum-single",
                Before::Absent,
                (6, 4, 2, 0),
                room(11_733, 300),
                0
            ),
            (
                "sanctum-single",
                Before::Lamports,
                (6, 4, 0, 2),
                room(11_733, 300),
                0
            ),
            (
                "sanctum-sols",
                Before::There,
                (8, 16, 0, 0),
                room(4_577, 201),
                0
            ),
            (
                "sanctum-sols",
                Before::Absent,
                (8, 8, 8, 0),
                room(6_320, 188),
                0
            ),
            (
                "sanctum-sols",
                Before::Lamports,
                (8, 8, 0, 8),
                room(6_936, 186),
                0
            ),
            ("saros", Before::There, (16, 32, 0, 0), room(21_391, 282), 0),
            (
                "saros",
                Before::Absent,
                (16, 16, 16, 0),
                room(23_158, 267),
                0
            ),
            (
                "saros",
                Before::Lamports,
                (16, 16, 0, 16),
                room(23_774, 263),
                0
            ),
            (
                "saros-dlmm",
                Before::There,
                (38, 76, 0, 0),
                room(20_443, 274),
                0
            ),
            (
                "saros-dlmm",
                Before::Absent,
                (38, 38, 38, 0),
                room(22_186, 260),
                0
            ),
            (
                "saros-dlmm",
                Before::Lamports,
                (38, 38, 0, 38),
                room(22_802, 256),
                0
            ),
            (
                "scale-amm",
                Before::There,
                (12, 24, 0, 0),
                room(25_044, 305),
                0
            ),
            (
                "scale-amm",
                Before::Absent,
                (12, 12, 12, 0),
                room(26_819, 288),
                0
            ),
            (
                "scale-amm",
                Before::Lamports,
                (12, 12, 0, 12),
                room(27_435, 283),
                0
            ),
            (
                "sendfun-amm",
                Before::There,
                (8, 16, 0, 0),
                room(6_198, 177),
                0
            ),
            (
                "sendfun-amm",
                Before::Absent,
                (8, 8, 8, 0),
                room(7_939, 173),
                0
            ),
            (
                "sendfun-amm",
                Before::Lamports,
                (8, 8, 0, 8),
                room(8_258, 173),
                0
            ),
            (
                "sendfun-launchpad",
                Before::There,
                (10, 20, 0, 0),
                room(6_713, 179),
                0
            ),
            (
                "sendfun-launchpad",
                Before::Absent,
                (10, 10, 10, 0),
                room(7_864, 175),
                0
            ),
            (
                "sendfun-launchpad",
                Before::Lamports,
                (10, 10, 0, 10),
                room(9_082, 174),
                0
            ),
            (
                "solayer",
                Before::There,
                (19, 38, 0, 0),
                room(18_627, 269),
                0
            ),
            (
                "solayer",
                Before::Absent,
                (19, 19, 19, 0),
                room(20_341, 254),
                0
            ),
            (
                "solayer",
                Before::Lamports,
                (19, 19, 0, 19),
                room(20_957, 250),
                0
            ),
            (
                "stabble-clmm",
                Before::There,
                (24, 48, 0, 0),
                room(43_625, 296),
                0
            ),
            (
                "stabble-clmm",
                Before::Absent,
                (24, 24, 24, 0),
                room(45_362, 287),
                0
            ),
            (
                "stabble-clmm",
                Before::Lamports,
                (24, 24, 0, 24),
                room(45_979, 284),
                0
            ),
            (
                "stabble-stable",
                Before::There,
                (124, 248, 0, 0),
                room(39_823, 294),
                0
            ),
            (
                "stabble-stable",
                Before::Absent,
                (124, 124, 124, 0),
                room(43_801, 282),
                0
            ),
            (
                "stabble-stable",
                Before::Lamports,
                (124, 124, 0, 124),
                room(44_417, 280),
                0
            ),
            (
                "stabble-weighted",
                Before::There,
                (103, 206, 0, 0),
                room(32_485, 297),
                0
            ),
            (
                "stabble-weighted",
                Before::Absent,
                (103, 103, 103, 0),
                room(36_463, 282),
                0
            ),
            (
                "stabble-weighted",
                Before::Lamports,
                (103, 103, 0, 103),
                room(37_079, 279),
                0
            ),
            (
                "stableswap",
                Before::There,
                (20, 40, 0, 0),
                room(16_326, 280),
                0
            ),
            (
                "stableswap",
                Before::Absent,
                (20, 20, 20, 0),
                room(20_053, 257),
                0
            ),
            (
                "stableswap",
                Before::Lamports,
                (20, 20, 0, 20),
                room(20_669, 252),
                0
            ),
            (
                "stake-pool",
                Before::There,
                (17, 17, 0, 0),
                room(11_524, 309),
                0
            ),
            (
                "stake-pool",
                Before::Absent,
                (17, 7, 10, 0),
                room(10_920, 271),
                0
            ),
            (
                "stake-pool",
                Before::Lamports,
                (17, 7, 0, 10),
                room(11_536, 262),
                0
            ),
            ("stepn", Before::There, (16, 32, 0, 0), room(24_928, 288), 0),
            (
                "stepn",
                Before::Absent,
                (16, 16, 16, 0),
                room(26_666, 274),
                0
            ),
            (
                "stepn",
                Before::Lamports,
                (16, 16, 0, 16),
                room(27_282, 270),
                0
            ),
            (
                "token-swap",
                Before::There,
                (16, 32, 0, 0),
                room(26_454, 293),
                0
            ),
            (
                "token-swap",
                Before::Absent,
                (16, 16, 16, 0),
                room(28_192, 279),
                0
            ),
            (
                "token-swap",
                Before::Lamports,
                (16, 16, 0, 16),
                room(28_808, 275),
                0
            ),
            (
                "trends",
                Before::There,
                (10, 20, 0, 0),
                room(12_894, 191),
                0
            ),
            (
                "trends",
                Before::Absent,
                (10, 10, 10, 0),
                room(14_637, 187),
                0
            ),
            (
                "trends",
                Before::Lamports,
                (10, 10, 0, 10),
                room(15_253, 186),
                0
            ),
            (
                "vault-liquid",
                Before::There,
                (6, 12, 0, 0),
                room(29_478, 283),
                0
            ),
            (
                "vault-liquid",
                Before::Absent,
                (6, 6, 6, 0),
                room(31_259, 272),
                0
            ),
            (
                "vault-liquid",
                Before::Lamports,
                (6, 6, 0, 6),
                room(31_875, 269),
                0
            ),
            (
                "virtuals",
                Before::There,
                (18, 36, 0, 0),
                room(10_182, 169),
                0
            ),
            (
                "virtuals",
                Before::Absent,
                (18, 18, 18, 0),
                room(10_721, 168),
                0
            ),
            (
                "virtuals",
                Before::Lamports,
                (18, 18, 0, 18),
                room(11_337, 168),
                0
            ),
            ("voltr", Before::There, (24, 48, 0, 0), room(26_864, 281), 0),
            (
                "voltr",
                Before::Absent,
                (24, 24, 24, 0),
                room(30_581, 265),
                0
            ),
            (
                "voltr",
                Before::Lamports,
                (24, 24, 0, 24),
                room(31_197, 262),
                0
            ),
            ("xorca", Before::There, (2, 4, 0, 0), room(5_298, 259), 0),
            ("xorca", Before::Absent, (2, 2, 2, 0), room(7_038, 225), 0),
            ("xorca", Before::Lamports, (2, 2, 0, 2), room(7_654, 219), 0),
        ],
        "by module and state: swaps, creations that found, made and made at an address with \
         lamports, the least room, the furthest a leg burnt over its number"
    );
}

/// What the swaps of one module came to, sent on a chain that had moved
/// since the caller's copy of it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Behind {
    /// The swaps one of whose creations met another thing than was said.
    swaps: u32,
    /// The most the creations of one transaction burnt over what was
    /// declared for them.
    most_undeclared: u64,
    /// The swaps that burnt past the limit declared, and the furthest.
    past: u32,
    furthest_past: u64,
    /// The least room a swap that stayed within its limit had.
    least_room: Option<u64>,
}

/// **What a copy of the chain that is behind it costs a transaction.** A
/// creation is declared from what the caller holds at the account's
/// address, and the chain can have moved since: the account closed,
/// lamports sent to an address that had none. The instruction then burns
/// what it meets, not what was said.
///
/// Every recorded pool of every module is swapped on as in the proof
/// above, with the limit declared from one state of the leg's token
/// accounts and the transaction sent on another:
///
/// - said there, and the ones the recorded chain does not have are
///   absent: each burns 9,014 units more than was declared for it under
///   the token program, and up to 16,495 under Token-2022;
/// - said there, and lamports are at their addresses: 3,081 more each;
/// - said absent, and lamports are at their addresses: 3,081 each.
///
/// The swap itself is held to all a swap is held to but the compute; the
/// compute is counted against the limit the copy declared. Nothing but
/// the margin and what a leg's number is over its burn pays for the
/// difference, and where they do not reach, the transaction is past its
/// limit: it would fail on chain, its fee paid. The counts are pinned.
#[test]
fn a_copy_behind_the_chain_declares_less_than_the_transaction_burns() {
    let behind = [
        ("found, and absent", Before::There, Before::Absent),
        ("found, and lamports", Before::There, Before::Lamports),
        ("absent, and lamports", Before::Absent, Before::Lamports),
    ];
    let mut seen: BTreeMap<(usize, &'static str), Behind> = BTreeMap::new();
    for (module, venue) in modules() {
        for (name, case, fresh) in recorded(&format!("{module}-")) {
            for pool in pools(venue, &case, &fresh) {
                let pair = pool.pair();
                for (input, mode) in [
                    (pair.quote.mint, Mode::ExactIn),
                    (pair.base.mint, Mode::ExactIn),
                    (pair.quote.mint, Mode::ExactOut),
                    (pair.base.mint, Mode::ExactOut),
                ] {
                    for (req, asked, pays) in requests(&fresh, &*pool, &input, mode) {
                        for (which, (how, said, is)) in behind.into_iter().enumerate() {
                            let what = format!("{name}: {asked} of {input}, {mode:?}, said {how}");
                            // The caller's copy, and what it declares.
                            let mut copy = fresh.clone();
                            prepare(&mut copy, &*pool, &req, said, &what);
                            let declared = swap(&mut copy, &*pool, &req)
                                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                            let Ok(limit) = declared.limit(&*pool, &req) else {
                                continue;
                            };
                            // The chain, and what the transaction met: the
                            // caller's leg, sent where the chain has moved.
                            // A leg is the same on the two but where its
                            // module reads the trader's account: Orca
                            // Whirlpool's, Meteora DLMM's and Meteora DLMM
                            // Pro's the account it pays into, for the memo it asks, and
                            // Heaven's the account of the coin, for the
                            // extensions it carries.
                            let mut bench = fresh.clone();
                            prepare(&mut bench, &*pool, &req, is, &what);
                            let on_the_chain = swap(&mut bench.clone(), &*pool, &req)
                                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                            if !["dlmm-pro", "heaven", "meteora-dlmm", "orca-whirlpool"]
                                .contains(&module)
                            {
                                assert_eq!(on_the_chain.leg, declared.leg, "{what}: the same leg");
                            }
                            let side = pair.side(&req.input).expect("a mint of the pool");
                            if !side.native {
                                let trader = bench.trader;
                                bench
                                    .fund(&trader, &side.mint, &side.token_program, req.max_in())
                                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                            }
                            let creations =
                                dad_conformance::proof::creations(&bench, &declared.leg);
                            let outcome = bench.run(&declared.leg);
                            let sent = dad_conformance::proof::Sent {
                                leg: declared.leg.clone(),
                                creations,
                                outcome,
                            };
                            if sent.creations == declared.creations {
                                // The recorded chain has every account
                                // of this leg: no copy of it is behind.
                                continue;
                            }
                            let ran = sent.ran().unwrap_or_else(|why| panic!("{what}: {why}"));
                            moves_what_the_leg_says(
                                &bench,
                                &case,
                                &*pool,
                                &req,
                                &ran,
                                (req.amount_in, pays),
                            )
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                            creations_burn_to_the_unit(&bench, &ran)
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            let said_units: u64 = declared
                                .creations
                                .iter()
                                .map(|creation| u64::from(creation.units()))
                                .sum();
                            let met_units: u64 = ran.creation_units().unwrap().iter().sum();
                            let burnt = ran.outcome.compute_units + 300;
                            let limit = u64::from(limit);
                            let entry = seen.entry((which, module)).or_default();
                            entry.swaps += 1;
                            entry.most_undeclared = entry
                                .most_undeclared
                                .max(met_units.saturating_sub(said_units));
                            if burnt > limit {
                                entry.past += 1;
                                entry.furthest_past = entry.furthest_past.max(burnt - limit);
                            } else {
                                let room = limit - burnt;
                                if entry.least_room.is_none_or(|least| room < least) {
                                    entry.least_room = Some(room);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let seen: Vec<_> = seen
        .into_iter()
        .map(|((which, module), seen)| {
            (
                behind[which].0,
                module,
                seen.swaps,
                seen.most_undeclared,
                (seen.past, seen.furthest_past),
                seen.least_room,
            )
        })
        .collect();
    for row in &seen {
        println!("{row:?}");
    }
    // Said there and absent: 39 swaps of 128 of Meteora DAMM v2, 31 of
    // 100 of Meteora DBC, one of 107 of Meteora DLMM, two of PumpSwap, 184
    // of 204 of Raydium CPMM and four of 60 of Raydium LaunchLab, whose
    // legs declare what their swaps burn and leave little but the margin,
    // are past their limit; every other module's swaps stay within
    // theirs, by what their legs' numbers are over their burn. Said there
    // and lamports: six of Boop.fun's eight, 88 of Meteora DAMM v2's, 94 of
    // Meteora DBC's, 24 of Meteora DLMM's, two of Moonit's, five of Orca
    // Whirlpool's, eight of Pump.fun's forty, whose legs declare what
    // their trades burn too, twelve of PumpSwap's 76, every one of Raydium
    // CPMM's, 18 of Raydium LaunchLab's, and two swaps in three of Raydium
    // V4. Said absent and lamports: none, on any module.
    let none = (0, 0);
    let PerenaHeadroom {
        stale: [found_absent, found_lamports, absent_lamports],
        ..
    } = perena_headroom();
    assert_eq!(
        seen,
        [
            (
                "found, and absent",
                "add-decimals",
                16,
                8_728,
                (8, 725),
                Some(175)
            ),
            (
                "found, and absent",
                "aldrin",
                16,
                8_730,
                (0, 0),
                Some(18_853)
            ),
            ("found, and absent", "archer", 4, 8_730, none, Some(16_712)),
            (
                "found, and absent",
                "bankineco",
                16,
                13_349,
                none,
                Some(6_152)
            ),
            (
                "found, and absent",
                "bonkswap",
                12,
                8730,
                (0, 0),
                Some(5358)
            ),
            ("found, and absent", "boop-fun", 8, 8_904, none, Some(551)),
            (
                "found, and absent",
                "byreal",
                16,
                15_485,
                none,
                Some(23_303)
            ),
            (
                "found, and absent",
                "crema",
                42,
                8_730,
                (0, 0),
                Some(42_318)
            ),
            (
                "found, and absent",
                "deriverse",
                4,
                8_730,
                none,
                Some(7_090)
            ),
            (
                "found, and absent",
                "dexlab",
                30,
                14265,
                (0, 0),
                Some(34772)
            ),
            (
                "found, and absent",
                "dlmm-pro",
                31,
                13_353,
                none,
                Some(10_291)
            ),
            (
                "found, and absent",
                "fluxbeam",
                36,
                13_982,
                none,
                Some(32_378)
            ),
            (
                "found, and absent",
                "gavel",
                40,
                8_730,
                (18, 1_470),
                Some(32)
            ),
            (
                "found, and absent",
                "guacswap",
                12,
                8730,
                (0, 0),
                Some(8067)
            ),
            ("found, and absent", "heaven", 20, 13_332, none, Some(7_365)),
            ("found, and absent", "helium", 4, 8_728, none, Some(68_690)),
            ("found, and absent", "huma", 8, 8_726, none, Some(13_174)),
            (
                "found, and absent",
                "hylo-exchange",
                22,
                8_728,
                none,
                Some(22_556)
            ),
            (
                "found, and absent",
                "jup-earn",
                42,
                15_764,
                none,
                Some(23_267)
            ),
            (
                "found, and absent",
                "juplend",
                24,
                15_746,
                none,
                Some(92_753)
            ),
            (
                "found, and absent",
                "m-swap",
                80,
                14_667,
                none,
                Some(53_676)
            ),
            (
                "found, and absent",
                "manifest",
                12,
                13_353,
                (2, 543),
                Some(3_504)
            ),
            (
                "found, and absent",
                "memefun",
                14,
                13_027,
                (7, 3_228),
                Some(150)
            ),
            ("found, and absent", "metadao", 16, 8_729, none, Some(2_385)),
            (
                "found, and absent",
                "meteora-damm-v1",
                28,
                8_730,
                none,
                Some(25_981)
            ),
            (
                "found, and absent",
                "meteora-damm-v2",
                128,
                13_980,
                (4, 3_031),
                Some(137)
            ),
            (
                "found, and absent",
                "meteora-dbc",
                100,
                13_373,
                (31, 2_834),
                Some(633)
            ),
            (
                "found, and absent",
                "meteora-dlmm",
                106,
                15_746,
                none,
                Some(696)
            ),
            ("found, and absent", "moonit", 24, 8_904, none, Some(2_971)),
            (
                "found, and absent",
                "omnipair",
                28,
                8730,
                (0, 0),
                Some(25_761)
            ),
            (
                "found, and absent",
                "openbook-v2",
                18,
                8_730,
                none,
                Some(9_311)
            ),
            ("found, and absent", "orca-v1", 12, 8_730, none, Some(860)),
            (
                "found, and absent",
                "orca-v2",
                24,
                8730,
                (0, 0),
                Some(15616)
            ),
            (
                "found, and absent",
                "orca-whirlpool",
                79,
                16_211,
                none,
                Some(1_672)
            ),
            (
                "found, and absent",
                "pancakeswap",
                20,
                13_985,
                none,
                Some(35_778)
            ),
            (
                "found, and absent",
                "penguin",
                12,
                8730,
                (0, 0),
                Some(18270)
            ),
            (
                "found, and absent",
                "perena",
                56,
                15_742,
                none,
                Some(found_absent)
            ),
            (
                "found, and absent",
                "pumpfun",
                48,
                13_946,
                none,
                Some(1_149)
            ),
            (
                "found, and absent",
                "pumpswap",
                76,
                26_981,
                (2, 6_850),
                Some(3_279)
            ),
            (
                "found, and absent",
                "raydium-clmm",
                32,
                15_746,
                none,
                Some(8_231)
            ),
            (
                "found, and absent",
                "raydium-cpmm",
                204,
                16_229,
                (184, 4_975),
                Some(3)
            ),
            (
                "found, and absent",
                "raydium-launchlab",
                60,
                16_229,
                none,
                Some(12_972)
            ),
            (
                "found, and absent",
                "raydium-v4",
                48,
                8_730,
                none,
                Some(1_124)
            ),
            ("found, and absent", "rise", 27, 13_350, none, Some(17_923)),
            ("found, and absent", "saber", 20, 8_730, none, Some(12_067)),
            (
                "found, and absent",
                "sanctum-infinity",
                40,
                8_730,
                none,
                Some(4_006)
            ),
            (
                "found, and absent",
                "sanctum-multi",
                4,
                8_901,
                none,
                Some(2_170)
            ),
            (
                "found, and absent",
                "sanctum-single",
                2,
                8_901,
                none,
                Some(4_366)
            ),
            (
                "found, and absent",
                "sanctum-sols",
                8,
                8_727,
                (8, 4_497),
                None
            ),
            ("found, and absent", "saros", 16, 8730, (0, 0), Some(10830)),
            (
                "found, and absent",
                "saros-dlmm",
                38,
                13988,
                (0, 0),
                Some(8111)
            ),
            (
                "found, and absent",
                "scale-amm",
                12,
                13_352,
                (0, 0),
                Some(11_361)
            ),
            (
                "found, and absent",
                "sendfun-amm",
                8,
                13_677,
                (8, 8_108),
                None
            ),
            (
                "found, and absent",
                "sendfun-launchpad",
                10,
                13_677,
                (10, 8_196),
                None
            ),
            ("found, and absent", "solayer", 19, 8_737, none, Some(7_656)),
            (
                "found, and absent",
                "stabble-clmm",
                24,
                8729,
                (0, 0),
                Some(34_546)
            ),
            (
                "found, and absent",
                "stabble-stable",
                124,
                15_765,
                none,
                Some(24_007)
            ),
            (
                "found, and absent",
                "stabble-weighted",
                103,
                15_485,
                none,
                Some(16_669)
            ),
            (
                "found, and absent",
                "stableswap",
                20,
                15_765,
                none,
                Some(259)
            ),
            (
                "found, and absent",
                "stake-pool",
                10,
                8_901,
                none,
                Some(103)
            ),
            ("found, and absent", "stepn", 16, 8730, (0, 0), Some(15568)),
            (
                "found, and absent",
                "token-swap",
                16,
                8730,
                (0, 0),
                Some(17375)
            ),
            ("found, and absent", "trends", 10, 13_353, none, Some(3_818)),
            (
                "found, and absent",
                "vault-liquid",
                6,
                8_725,
                none,
                Some(20_404)
            ),
            (
                "found, and absent",
                "virtuals",
                18,
                8_729,
                (12, 1_513),
                Some(887)
            ),
            ("found, and absent", "voltr", 24, 15_745, none, Some(10_787)),
            ("found, and absent", "xorca", 2, 8_726, (2, 3_779), None),
            (
                "found, and lamports",
                "add-decimals",
                16,
                11_809,
                (16, 3_806),
                None
            ),
            (
                "found, and lamports",
                "aldrin",
                16,
                11_811,
                (0, 0),
                Some(15_772)
            ),
            (
                "found, and lamports",
                "archer",
                4,
                11_811,
                none,
                Some(13_631)
            ),
            (
                "found, and lamports",
                "bankineco",
                16,
                16_430,
                none,
                Some(3_071)
            ),
            (
                "found, and lamports",
                "bonkswap",
                12,
                11811,
                (0, 0),
                Some(2277)
            ),
            (
                "found, and lamports",
                "boop-fun",
                8,
                11_985,
                (6, 2_530),
                Some(347)
            ),
            (
                "found, and lamports",
                "byreal",
                16,
                18_566,
                none,
                Some(20_222)
            ),
            (
                "found, and lamports",
                "crema",
                42,
                11_811,
                (0, 0),
                Some(39_237)
            ),
            (
                "found, and lamports",
                "deriverse",
                4,
                11_811,
                none,
                Some(4_009)
            ),
            (
                "found, and lamports",
                "dexlab",
                30,
                17346,
                (0, 0),
                Some(31691)
            ),
            (
                "found, and lamports",
                "dlmm-pro",
                31,
                16_434,
                none,
                Some(7_210)
            ),
            (
                "found, and lamports",
                "fluxbeam",
                36,
                17_063,
                none,
                Some(29_297)
            ),
            (
                "found, and lamports",
                "gavel",
                40,
                11_811,
                (40, 4_551),
                None
            ),
            (
                "found, and lamports",
                "guacswap",
                12,
                11811,
                (0, 0),
                Some(4986)
            ),
            (
                "found, and lamports",
                "heaven",
                20,
                16_413,
                none,
                Some(4_284)
            ),
            (
                "found, and lamports",
                "helium",
                4,
                11_809,
                none,
                Some(65_609)
            ),
            ("found, and lamports", "huma", 8, 11_807, none, Some(10_093)),
            (
                "found, and lamports",
                "hylo-exchange",
                22,
                11_809,
                none,
                Some(19_475)
            ),
            (
                "found, and lamports",
                "jup-earn",
                42,
                18_845,
                none,
                Some(20_186)
            ),
            (
                "found, and lamports",
                "juplend",
                24,
                18_827,
                none,
                Some(89_672)
            ),
            (
                "found, and lamports",
                "m-swap",
                80,
                17_748,
                none,
                Some(50_595)
            ),
            (
                "found, and lamports",
                "manifest",
                12,
                16_434,
                (2, 3_624),
                Some(423)
            ),
            (
                "found, and lamports",
                "memefun",
                14,
                16_108,
                (10, 6_309),
                Some(1_630)
            ),
            (
                "found, and lamports",
                "metadao",
                16,
                11_810,
                (4, 696),
                Some(311)
            ),
            (
                "found, and lamports",
                "meteora-damm-v1",
                28,
                11_811,
                none,
                Some(22_900)
            ),
            (
                "found, and lamports",
                "meteora-damm-v2",
                128,
                17_061,
                (62, 6_112),
                Some(26)
            ),
            (
                "found, and lamports",
                "meteora-dbc",
                100,
                16_454,
                (94, 5_915),
                Some(25)
            ),
            (
                "found, and lamports",
                "meteora-dlmm",
                106,
                18_827,
                (8, 2_385),
                Some(15)
            ),
            (
                "found, and lamports",
                "moonit",
                24,
                11_985,
                (2, 110),
                Some(309)
            ),
            (
                "found, and lamports",
                "omnipair",
                28,
                11_811,
                (0, 0),
                Some(22_680)
            ),
            (
                "found, and lamports",
                "openbook-v2",
                18,
                11_811,
                none,
                Some(6_230)
            ),
            (
                "found, and lamports",
                "orca-v1",
                12,
                11_811,
                (12, 2_221),
                None
            ),
            (
                "found, and lamports",
                "orca-v2",
                24,
                11811,
                (0, 0),
                Some(12535)
            ),
            (
                "found, and lamports",
                "orca-whirlpool",
                79,
                19_292,
                (5, 1_409),
                Some(228)
            ),
            (
                "found, and lamports",
                "pancakeswap",
                20,
                17_066,
                none,
                Some(32_697)
            ),
            (
                "found, and lamports",
                "penguin",
                12,
                11811,
                (0, 0),
                Some(15189)
            ),
            (
                "found, and lamports",
                "perena",
                56,
                18_823,
                none,
                Some(found_lamports)
            ),
            (
                "found, and lamports",
                "pumpfun",
                48,
                17_027,
                (10, 1_932),
                Some(119)
            ),
            (
                "found, and lamports",
                "pumpswap",
                76,
                33_143,
                (12, 13_012),
                Some(1_299)
            ),
            (
                "found, and lamports",
                "raydium-clmm",
                32,
                18_827,
                none,
                Some(5_150)
            ),
            (
                "found, and lamports",
                "raydium-cpmm",
                204,
                19_310,
                (204, 8_056),
                None
            ),
            (
                "found, and lamports",
                "raydium-launchlab",
                60,
                19_310,
                none,
                Some(9_891)
            ),
            (
                "found, and lamports",
                "raydium-v4",
                48,
                11_811,
                (32, 1_957),
                Some(482)
            ),
            (
                "found, and lamports",
                "rise",
                27,
                16_431,
                none,
                Some(14_842)
            ),
            (
                "found, and lamports",
                "saber",
                20,
                11_811,
                none,
                Some(8_986)
            ),
            (
                "found, and lamports",
                "sanctum-infinity",
                40,
                11_811,
                none,
                Some(925)
            ),
            (
                "found, and lamports",
                "sanctum-multi",
                4,
                11_982,
                (2, 911),
                Some(1_170)
            ),
            (
                "found, and lamports",
                "sanctum-single",
                2,
                11_982,
                none,
                Some(1_285)
            ),
            (
                "found, and lamports",
                "sanctum-sols",
                8,
                11_808,
                (8, 7_578),
                None
            ),
            (
                "found, and lamports",
                "saros",
                16,
                11811,
                (0, 0),
                Some(7749)
            ),
            (
                "found, and lamports",
                "saros-dlmm",
                38,
                17069,
                (0, 0),
                Some(5030)
            ),
            (
                "found, and lamports",
                "scale-amm",
                12,
                16_433,
                (0, 0),
                Some(8_280)
            ),
            (
                "found, and lamports",
                "sendfun-amm",
                8,
                16_758,
                (8, 11_189),
                None
            ),
            (
                "found, and lamports",
                "sendfun-launchpad",
                10,
                16_758,
                (10, 11_277),
                None
            ),
            (
                "found, and lamports",
                "solayer",
                19,
                11_818,
                none,
                Some(4_575)
            ),
            (
                "found, and lamports",
                "stabble-clmm",
                24,
                11_810,
                (0, 0),
                Some(31_465)
            ),
            (
                "found, and lamports",
                "stabble-stable",
                124,
                18_846,
                none,
                Some(20_926)
            ),
            (
                "found, and lamports",
                "stabble-weighted",
                103,
                18_566,
                none,
                Some(13_588)
            ),
            (
                "found, and lamports",
                "stableswap",
                20,
                18_846,
                (4, 2_822),
                Some(674)
            ),
            (
                "found, and lamports",
                "stake-pool",
                10,
                11_982,
                (4, 2_978),
                Some(937)
            ),
            (
                "found, and lamports",
                "stepn",
                16,
                11811,
                (0, 0),
                Some(12487)
            ),
            (
                "found, and lamports",
                "token-swap",
                16,
                11811,
                (0, 0),
                Some(14294)
            ),
            ("found, and lamports", "trends", 10, 16_434, none, Some(737)),
            (
                "found, and lamports",
                "vault-liquid",
                6,
                11_806,
                none,
                Some(17_323)
            ),
            (
                "found, and lamports",
                "virtuals",
                18,
                11_810,
                (18, 4_594),
                None
            ),
            (
                "found, and lamports",
                "voltr",
                24,
                18_826,
                none,
                Some(7_706)
            ),
            ("found, and lamports", "xorca", 2, 11_807, (2, 6_860), None),
            (
                "absent, and lamports",
                "add-decimals",
                16,
                2_795,
                none,
                Some(7_011)
            ),
            (
                "absent, and lamports",
                "aldrin",
                16,
                2_797,
                (0, 0),
                Some(26_589)
            ),
            (
                "absent, and lamports",
                "archer",
                4,
                2_797,
                none,
                Some(24_448)
            ),
            (
                "absent, and lamports",
                "bankineco",
                16,
                2_814,
                none,
                Some(18_417)
            ),
            (
                "absent, and lamports",
                "bonkswap",
                12,
                2797,
                (0, 0),
                Some(13094)
            ),
            (
                "absent, and lamports",
                "boop-fun",
                8,
                2_971,
                none,
                Some(8_287)
            ),
            (
                "absent, and lamports",
                "byreal",
                16,
                2_815,
                none,
                Some(33_698)
            ),
            (
                "absent, and lamports",
                "crema",
                42,
                2_797,
                (0, 0),
                Some(50_054)
            ),
            (
                "absent, and lamports",
                "deriverse",
                4,
                2_797,
                none,
                Some(14_826)
            ),
            (
                "absent, and lamports",
                "dexlab",
                30,
                2815,
                (0, 0),
                Some(49202)
            ),
            (
                "absent, and lamports",
                "dlmm-pro",
                31,
                2_811,
                none,
                Some(21_735)
            ),
            (
                "absent, and lamports",
                "fluxbeam",
                36,
                2_815,
                none,
                Some(49_091)
            ),
            (
                "absent, and lamports",
                "gavel",
                40,
                2_797,
                none,
                Some(6_266)
            ),
            (
                "absent, and lamports",
                "guacswap",
                12,
                2797,
                (0, 0),
                Some(15803)
            ),
            (
                "absent, and lamports",
                "heaven",
                20,
                2_811,
                none,
                Some(17_398)
            ),
            (
                "absent, and lamports",
                "helium",
                4,
                2_795,
                none,
                Some(76_426)
            ),
            ("absent, and lamports", "huma", 8, 2_793, none, Some(20_910)),
            (
                "absent, and lamports",
                "hylo-exchange",
                22,
                2_795,
                none,
                Some(30_292)
            ),
            (
                "absent, and lamports",
                "jup-earn",
                42,
                2_795,
                none,
                Some(39_980)
            ),
            (
                "absent, and lamports",
                "juplend",
                24,
                2_815,
                none,
                Some(100_489)
            ),
            (
                "absent, and lamports",
                "m-swap",
                80,
                2_811,
                none,
                Some(70_389)
            ),
            (
                "absent, and lamports",
                "manifest",
                12,
                2_811,
                none,
                Some(11_240)
            ),
            (
                "absent, and lamports",
                "memefun",
                14,
                2_811,
                none,
                Some(8_984)
            ),
            (
                "absent, and lamports",
                "metadao",
                16,
                2_796,
                none,
                Some(10_121)
            ),
            (
                "absent, and lamports",
                "meteora-damm-v1",
                28,
                2_797,
                none,
                Some(33_717)
            ),
            (
                "absent, and lamports",
                "meteora-damm-v2",
                128,
                2_811,
                none,
                Some(7_873)
            ),
            (
                "absent, and lamports",
                "meteora-dbc",
                100,
                2_811,
                none,
                Some(7_203)
            ),
            (
                "absent, and lamports",
                "meteora-dlmm",
                106,
                2_815,
                none,
                Some(10_784)
            ),
            (
                "absent, and lamports",
                "moonit",
                24,
                2_971,
                none,
                Some(10_707)
            ),
            (
                "absent, and lamports",
                "omnipair",
                28,
                2797,
                (0, 0),
                Some(33_497)
            ),
            (
                "absent, and lamports",
                "openbook-v2",
                18,
                2_797,
                none,
                Some(17_047)
            ),
            (
                "absent, and lamports",
                "orca-v1",
                12,
                2_797,
                none,
                Some(8_596)
            ),
            (
                "absent, and lamports",
                "orca-v2",
                24,
                2797,
                (0, 0),
                Some(23352)
            ),
            (
                "absent, and lamports",
                "orca-whirlpool",
                79,
                2_815,
                none,
                Some(9_407)
            ),
            (
                "absent, and lamports",
                "pancakeswap",
                20,
                2_811,
                none,
                Some(43_513)
            ),
            (
                "absent, and lamports",
                "penguin",
                12,
                2797,
                (0, 0),
                Some(26006)
            ),
            (
                "absent, and lamports",
                "perena",
                56,
                2_811,
                none,
                Some(absent_lamports)
            ),
            (
                "absent, and lamports",
                "pumpfun",
                48,
                532,
                none,
                Some(17_862)
            ),
            (
                "absent, and lamports",
                "pumpswap",
                76,
                5_869,
                none,
                Some(17_421)
            ),
            (
                "absent, and lamports",
                "raydium-clmm",
                32,
                2_815,
                none,
                Some(15_966)
            ),
            (
                "absent, and lamports",
                "raydium-cpmm",
                204,
                2_815,
                none,
                Some(6_395)
            ),
            (
                "absent, and lamports",
                "raydium-launchlab",
                60,
                2_815,
                none,
                Some(20_708)
            ),
            (
                "absent, and lamports",
                "raydium-v4",
                48,
                2_797,
                none,
                Some(8_860)
            ),
            (
                "absent, and lamports",
                "rise",
                27,
                2_814,
                none,
                Some(25_659)
            ),
            (
                "absent, and lamports",
                "saber",
                20,
                2_797,
                none,
                Some(19_803)
            ),
            (
                "absent, and lamports",
                "sanctum-infinity",
                40,
                2_797,
                none,
                Some(11_742)
            ),
            (
                "absent, and lamports",
                "sanctum-multi",
                4,
                2_968,
                none,
                Some(9_906)
            ),
            (
                "absent, and lamports",
                "sanctum-single",
                2,
                2_968,
                none,
                Some(12_102)
            ),
            (
                "absent, and lamports",
                "sanctum-sols",
                8,
                2_794,
                none,
                Some(3_239)
            ),
            (
                "absent, and lamports",
                "saros",
                16,
                2797,
                (0, 0),
                Some(18566)
            ),
            (
                "absent, and lamports",
                "saros-dlmm",
                38,
                2815,
                (0, 0),
                Some(19105)
            ),
            (
                "absent, and lamports",
                "scale-amm",
                12,
                2_815,
                (0, 0),
                Some(23_738)
            ),
            (
                "absent, and lamports",
                "sendfun-amm",
                8,
                2_811,
                none,
                Some(4_559)
            ),
            (
                "absent, and lamports",
                "sendfun-launchpad",
                10,
                2_811,
                none,
                Some(4_783)
            ),
            (
                "absent, and lamports",
                "solayer",
                19,
                2_804,
                none,
                Some(15_392)
            ),
            (
                "absent, and lamports",
                "stabble-clmm",
                24,
                2796,
                (0, 0),
                Some(42_281)
            ),
            (
                "absent, and lamports",
                "stabble-stable",
                124,
                2_815,
                none,
                Some(40_720)
            ),
            (
                "absent, and lamports",
                "stabble-weighted",
                103,
                2_815,
                none,
                Some(26_749)
            ),
            (
                "absent, and lamports",
                "stableswap",
                20,
                2_815,
                none,
                Some(16_972)
            ),
            (
                "absent, and lamports",
                "stake-pool",
                10,
                2_968,
                none,
                Some(7_839)
            ),
            (
                "absent, and lamports",
                "stepn",
                16,
                2797,
                (0, 0),
                Some(23304)
            ),
            (
                "absent, and lamports",
                "token-swap",
                16,
                2797,
                (0, 0),
                Some(25111)
            ),
            (
                "absent, and lamports",
                "trends",
                10,
                2_811,
                none,
                Some(11_554)
            ),
            (
                "absent, and lamports",
                "vault-liquid",
                6,
                2_792,
                none,
                Some(28_140)
            ),
            (
                "absent, and lamports",
                "virtuals",
                18,
                2_796,
                none,
                Some(6_223)
            ),
            (
                "absent, and lamports",
                "voltr",
                24,
                2_812,
                none,
                Some(27_399)
            ),
            ("absent, and lamports", "xorca", 2, 2_793, none, Some(3_957)),
        ],
        "by what the copy said and what the chain had, and by module: the swaps whose \
         creations met another thing, the most their creations burnt over what was declared \
         for them, the swaps past their limit and the furthest, the least room of the others"
    );
}

/// `true` where a caller wraps SOL for this side of a pool: wrapped SOL
/// that the venue takes from a token account.
fn wrapped(side: &Side) -> bool {
    side.mint == WRAPPED_SOL_MINT && !side.native
}

/// **A copy behind the chain on both accounts of a leg.** In the proof
/// above the trader's account of the input is there in every state: the
/// bench gives the trader what the swap takes, so one account of a leg
/// can be behind and not the other. A caller that pays in SOL where the
/// venue takes wrapped SOL from a token account has no such account to
/// begin with: its transaction creates it, sends it the lamports, has
/// the token program count them, and closes it after the leg. Neither
/// account of the leg has to be there before, and a copy can be behind
/// on both.
///
/// Every recorded pool that takes wrapped SOL that way is swapped on, at
/// the amounts of the proofs above, with the transaction such a caller
/// sends: the three instructions of the compute budget program, a
/// creation for each token account of the leg as the copy has it, the
/// lamports and `sync_native`, the leg, and the close of the wrapped
/// account. The limit is the one the copy declares. The swap pays what
/// was quoted; each creation burns what the model says of what it met,
/// to the unit, the one of the account the transaction closes among
/// them; and the transaction's compute is counted against the limit.
/// The swaps counted are those where both creations met another thing
/// than the copy said. The counts are pinned.
#[test]
fn a_copy_behind_on_both_accounts_of_a_leg_declares_less_still() {
    let behind = [
        ("found, and absent", Before::There, Before::Absent),
        ("found, and lamports", Before::There, Before::Lamports),
        ("absent, and lamports", Before::Absent, Before::Lamports),
    ];
    let mut seen: BTreeMap<(usize, &'static str), Behind> = BTreeMap::new();
    for (module, venue) in modules() {
        for (name, case, fresh) in recorded(&format!("{module}-")) {
            for pool in pools(venue, &case, &fresh) {
                let pair = pool.pair();
                for (input, mode) in [
                    (pair.quote.mint, Mode::ExactIn),
                    (pair.base.mint, Mode::ExactIn),
                    (pair.quote.mint, Mode::ExactOut),
                    (pair.base.mint, Mode::ExactOut),
                ] {
                    if !wrapped(&pair.side(&input).expect("a mint of the pool")) {
                        continue;
                    }
                    for (req, asked, pays) in requests(&fresh, &*pool, &input, mode) {
                        for (which, (how, said, is)) in behind.into_iter().enumerate() {
                            let what = format!("{name}: {asked} of {input}, {mode:?}, said {how}");
                            // The caller's copy, and the chain: neither
                            // is given the input.
                            let mut copy = fresh.clone();
                            let mut bench = fresh.clone();
                            let leg = put(&mut copy, &*pool, &req, said, &what);
                            assert_eq!(
                                put(&mut bench, &*pool, &req, is, &what),
                                leg,
                                "{what}: the same leg"
                            );
                            let mut instructions = vec![
                                ix::compute_unit_limit(COMPUTE_UNITS_MOST),
                                ix::compute_unit_price(1_000),
                                ix::loaded_accounts_data_size_limit(LOADED_BYTES_MOST),
                            ];
                            // Each creation as the copy has it, and as
                            // the chain does.
                            let (mut declared, mut met, mut at) =
                                (Vec::new(), Vec::new(), Vec::new());
                            for account in &leg.token_accounts {
                                let of = |chain: &Bench| {
                                    ix::create_associated_account(
                                        &bench.payer,
                                        &account.owner,
                                        &account.mint,
                                        &account.token_program,
                                        &chain.chain(),
                                    )
                                    .unwrap_or_else(|| panic!("{what}: no creation"))
                                };
                                let (create, said) = of(&copy);
                                at.push(instructions.len());
                                instructions.push(create);
                                declared.push(said);
                                met.push(of(&bench).1);
                            }
                            let behind_on =
                                declared.iter().zip(&met).filter(|(a, b)| a != b).count();
                            instructions.push(ix::transfer(
                                &bench.trader,
                                &leg.source,
                                req.max_in(),
                            ));
                            instructions.push(ix::sync_native(&TOKEN_PROGRAM, &leg.source));
                            instructions.extend(leg.before.iter().cloned());
                            instructions.push(leg.swap.clone());
                            instructions.push(ix::close_account(
                                &TOKEN_PROGRAM,
                                &leg.source,
                                &bench.trader,
                                &bench.trader,
                            ));
                            let units = LegUnits::of(pool.info(), &req, &leg);
                            let Ok((limit, _)) = compute_limit(&[units], &declared) else {
                                continue;
                            };
                            let outcome = bench
                                .send(&instructions)
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            let paid = outcome.token_delta(&leg.destination);
                            assert_eq!(paid, i128::from(pays), "{what}: paid");
                            let mut met_units = 0;
                            for ((account, creation), at) in
                                leg.token_accounts.iter().zip(&met).zip(&at)
                            {
                                let model = creation_model(&bench, &outcome, account, creation)
                                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                                assert_eq!(outcome.units[*at], model, "{what}: {creation:?}");
                                met_units += model;
                            }
                            if behind_on != 2 {
                                // The recorded chain has an account of
                                // this leg: the copy is behind on one.
                                continue;
                            }
                            let said_units: u64 = declared
                                .iter()
                                .map(|creation| u64::from(creation.units()))
                                .sum();
                            let burnt = outcome.compute_units;
                            let limit = u64::from(limit);
                            let entry = seen.entry((which, module)).or_default();
                            entry.swaps += 1;
                            entry.most_undeclared = entry
                                .most_undeclared
                                .max(met_units.saturating_sub(said_units));
                            if burnt > limit {
                                entry.past += 1;
                                entry.furthest_past = entry.furthest_past.max(burnt - limit);
                            } else {
                                let room = limit - burnt;
                                if entry.least_room.is_none_or(|least| room < least) {
                                    entry.least_room = Some(room);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let seen: Vec<_> = seen
        .into_iter()
        .map(|((which, module), seen)| {
            (
                behind[which].0,
                module,
                seen.swaps,
                seen.most_undeclared,
                (seen.past, seen.furthest_past),
                seen.least_room,
            )
        })
        .collect();
    for row in &seen {
        println!("{row:?}");
    }
    // Said there and absent: six of ten of Heaven, all but four of 60 of
    // Meteora DAMM v2, every one of Meteora DBC, of Raydium CPMM, of
    // Raydium LaunchLab and of Raydium V4, 19 of 36 of Meteora DLMM, one
    // of Raydium CLMM, half of Orca Whirlpool's and 14 of 22 of PumpSwap are
    // past their limit, and none of Meteora DAMM v1. Said there and
    // lamports: all of them but seven of Meteora DAMM v1, fifteen of
    // Meteora DLMM, eight of Meteora DLMM Pro, four of Raydium CLMM,
    // fourteen of Orca Whirlpool and every one of PancakeSwap.
    // Said absent and lamports: none. Archer's swaps are past their limit
    // in none of the three, and one of Manifest's two in each of the first
    // two, by up to 3,635 and 9,797 units. One of Deriverse's two said
    // there and absent, by 2,368 units, and both said there and lamports,
    // by up to 8,530: its legs declare what their walks' steps burn, a few
    // thousand units over it.
    let none = (0, 0);
    assert_eq!(
        seen,
        [
            (
                "found, and absent",
                "aldrin",
                4,
                17_804,
                (0, 0),
                Some(9_811)
            ),
            ("found, and absent", "archer", 2, 17_804, none, Some(10_858)),
            (
                "found, and absent",
                "bonkswap",
                2,
                17804,
                (0, 0),
                Some(2593)
            ),
            ("found, and absent", "byreal", 4, 17_804, none, Some(18_146)),
            (
                "found, and absent",
                "crema",
                10,
                17_804,
                (0, 0),
                Some(42_500)
            ),
            (
                "found, and absent",
                "deriverse",
                2,
                17_804,
                (1, 2_412),
                Some(256)
            ),
            (
                "found, and absent",
                "dexlab",
                10,
                23056,
                (0, 0),
                Some(29122)
            ),
            ("found, and absent", "dlmm-pro", 14, 22_427, none, Some(748)),
            (
                "found, and absent",
                "fluxbeam",
                14,
                23_056,
                none,
                Some(22_835)
            ),
            ("found, and absent", "gavel", 16, 17_804, (16, 10_188), None),
            ("found, and absent", "guacswap", 4, 17804, (0, 0), Some(135)),
            (
                "found, and absent",
                "heaven",
                10,
                22_406,
                (6, 2_178),
                Some(138)
            ),
            (
                "found, and absent",
                "jup-earn",
                2,
                17_801,
                none,
                Some(47_187)
            ),
            (
                "found, and absent",
                "manifest",
                6,
                22_427,
                (6, 10_086),
                None
            ),
            ("found, and absent", "memefun", 8, 22_101, (8, 12_771), None),
            (
                "found, and absent",
                "meteora-damm-v1",
                10,
                17_804,
                none,
                Some(16_644)
            ),
            (
                "found, and absent",
                "meteora-damm-v2",
                60,
                23_054,
                (55, 12_574),
                Some(4)
            ),
            (
                "found, and absent",
                "meteora-dbc",
                40,
                22_447,
                (40, 12_377),
                None
            ),
            (
                "found, and absent",
                "meteora-dlmm",
                36,
                23_056,
                (22, 8_847),
                Some(2_949)
            ),
            (
                "found, and absent",
                "omnipair",
                4,
                17_804,
                (0, 0),
                Some(18_472)
            ),
            (
                "found, and absent",
                "openbook-v2",
                2,
                17_804,
                none,
                Some(1_275)
            ),
            ("found, and absent", "orca-v1", 4, 17_804, (4, 7_493), None),
            ("found, and absent", "orca-v2", 8, 17804, (0, 0), Some(6366)),
            (
                "found, and absent",
                "orca-whirlpool",
                32,
                25_285,
                (16, 7_871),
                Some(2_626)
            ),
            (
                "found, and absent",
                "pancakeswap",
                10,
                23_059,
                none,
                Some(28_063)
            ),
            ("found, and absent", "penguin", 6, 17804, (0, 0), Some(8792)),
            (
                "found, and absent",
                "pumpswap",
                22,
                22_427,
                (14, 4_304),
                Some(398)
            ),
            (
                "found, and absent",
                "raydium-clmm",
                6,
                17_804,
                (1, 1_312),
                Some(1_753)
            ),
            (
                "found, and absent",
                "raydium-cpmm",
                60,
                17_804,
                (60, 10_394),
                None
            ),
            (
                "found, and absent",
                "raydium-launchlab",
                20,
                23_056,
                none,
                Some(3_429)
            ),
            (
                "found, and absent",
                "raydium-v4",
                16,
                17_804,
                (16, 7_781),
                None
            ),
            ("found, and absent", "rise", 12, 22_424, none, Some(28_031)),
            ("found, and absent", "saber", 2, 17_804, none, Some(75_969)),
            (
                "found, and absent",
                "sanctum-infinity",
                20,
                17_804,
                (4, 5_134),
                Some(8_701)
            ),
            (
                "found, and absent",
                "sanctum-sols",
                4,
                17_801,
                (4, 11_615),
                None
            ),
            ("found, and absent", "saros", 2, 17804, (0, 0), Some(2769)),
            (
                "found, and absent",
                "scale-amm",
                2,
                17_804,
                (0, 0),
                Some(13_677)
            ),
            (
                "found, and absent",
                "sendfun-amm",
                4,
                22_751,
                (4, 17_651),
                None
            ),
            (
                "found, and absent",
                "sendfun-launchpad",
                6,
                22_751,
                (6, 17_739),
                None
            ),
            (
                "found, and absent",
                "stabble-stable",
                10,
                17_804,
                none,
                Some(39_881)
            ),
            (
                "found, and absent",
                "stabble-weighted",
                22,
                17_804,
                none,
                Some(17_044)
            ),
            ("found, and absent", "stepn", 2, 17804, (0, 0), Some(7525)),
            (
                "found, and absent",
                "token-swap",
                2,
                17804,
                (0, 0),
                Some(12575)
            ),
            ("found, and absent", "trends", 6, 22_427, (6, 5_176), None),
            ("found, and absent", "voltr", 2, 17_801, none, Some(18_666)),
            (
                "found, and lamports",
                "aldrin",
                4,
                23_966,
                (0, 0),
                Some(3_649)
            ),
            (
                "found, and lamports",
                "archer",
                2,
                23_966,
                none,
                Some(4_696)
            ),
            ("found, and lamports", "bonkswap", 2, 23966, (2, 3569), None),
            (
                "found, and lamports",
                "byreal",
                4,
                23_966,
                none,
                Some(11_984)
            ),
            (
                "found, and lamports",
                "crema",
                10,
                23_966,
                (0, 0),
                Some(36_338)
            ),
            (
                "found, and lamports",
                "deriverse",
                2,
                23_966,
                (2, 8_574),
                None
            ),
            (
                "found, and lamports",
                "dexlab",
                10,
                29218,
                (0, 0),
                Some(22960)
            ),
            (
                "found, and lamports",
                "dlmm-pro",
                14,
                28_589,
                (2, 5_414),
                Some(273)
            ),
            (
                "found, and lamports",
                "fluxbeam",
                14,
                29_218,
                none,
                Some(16_673)
            ),
            (
                "found, and lamports",
                "gavel",
                16,
                23_966,
                (16, 16_350),
                None
            ),
            ("found, and lamports", "guacswap", 4, 23966, (4, 6027), None),
            (
                "found, and lamports",
                "heaven",
                10,
                28_568,
                (10, 8_340),
                None
            ),
            (
                "found, and lamports",
                "jup-earn",
                2,
                23_963,
                none,
                Some(41_025)
            ),
            (
                "found, and lamports",
                "manifest",
                6,
                28_589,
                (6, 16_248),
                None
            ),
            (
                "found, and lamports",
                "memefun",
                8,
                28_263,
                (8, 18_933),
                None
            ),
            (
                "found, and lamports",
                "meteora-damm-v1",
                10,
                23_966,
                none,
                Some(10_482)
            ),
            (
                "found, and lamports",
                "meteora-damm-v2",
                60,
                29_216,
                (60, 18_736),
                None
            ),
            (
                "found, and lamports",
                "meteora-dbc",
                40,
                28_609,
                (40, 18_539),
                None
            ),
            (
                "found, and lamports",
                "meteora-dlmm",
                36,
                29_218,
                (24, 15_009),
                Some(5_391)
            ),
            (
                "found, and lamports",
                "omnipair",
                4,
                23_966,
                (0, 0),
                Some(12_310)
            ),
            (
                "found, and lamports",
                "openbook-v2",
                2,
                23_966,
                (1, 4_887),
                Some(8_891)
            ),
            (
                "found, and lamports",
                "orca-v1",
                4,
                23_966,
                (4, 13_655),
                None
            ),
            (
                "found, and lamports",
                "orca-v2",
                8,
                23966,
                (0, 0),
                Some(204)
            ),
            (
                "found, and lamports",
                "orca-whirlpool",
                32,
                31_447,
                (18, 14_033),
                Some(883)
            ),
            (
                "found, and lamports",
                "pancakeswap",
                10,
                29_221,
                none,
                Some(21_901)
            ),
            (
                "found, and lamports",
                "penguin",
                6,
                23966,
                (0, 0),
                Some(2630)
            ),
            (
                "found, and lamports",
                "pumpswap",
                22,
                28_589,
                (22, 10_466),
                None
            ),
            (
                "found, and lamports",
                "raydium-clmm",
                6,
                23_966,
                (2, 7_474),
                Some(11_525)
            ),
            (
                "found, and lamports",
                "raydium-cpmm",
                60,
                23_966,
                (60, 16_556),
                None
            ),
            (
                "found, and lamports",
                "raydium-launchlab",
                20,
                29_218,
                (6, 2_733),
                Some(512)
            ),
            (
                "found, and lamports",
                "raydium-v4",
                16,
                23_966,
                (16, 13_943),
                None
            ),
            (
                "found, and lamports",
                "rise",
                12,
                28_586,
                none,
                Some(21_869)
            ),
            (
                "found, and lamports",
                "saber",
                2,
                23_966,
                none,
                Some(69_807)
            ),
            (
                "found, and lamports",
                "sanctum-infinity",
                20,
                23_966,
                (4, 11_296),
                Some(2_539)
            ),
            (
                "found, and lamports",
                "sanctum-sols",
                4,
                23_963,
                (4, 17_777),
                None
            ),
            (
                "found, and lamports",
                "saros",
                2,
                23966,
                (1, 3393),
                Some(1849)
            ),
            (
                "found, and lamports",
                "scale-amm",
                2,
                23_966,
                (0, 0),
                Some(7_515)
            ),
            (
                "found, and lamports",
                "sendfun-amm",
                4,
                28_913,
                (4, 23_813),
                None
            ),
            (
                "found, and lamports",
                "sendfun-launchpad",
                6,
                28_913,
                (6, 23_901),
                None
            ),
            (
                "found, and lamports",
                "stabble-stable",
                10,
                23_966,
                none,
                Some(33_719)
            ),
            (
                "found, and lamports",
                "stabble-weighted",
                22,
                23_966,
                none,
                Some(10_882)
            ),
            ("found, and lamports", "stepn", 2, 23966, (0, 0), Some(1363)),
            (
                "found, and lamports",
                "token-swap",
                2,
                23966,
                (0, 0),
                Some(6413)
            ),
            (
                "found, and lamports",
                "trends",
                6,
                28_589,
                (6, 11_338),
                None
            ),
            (
                "found, and lamports",
                "voltr",
                2,
                23_963,
                none,
                Some(12_504)
            ),
            (
                "absent, and lamports",
                "aldrin",
                4,
                5_938,
                (0, 0),
                Some(25_282)
            ),
            (
                "absent, and lamports",
                "archer",
                2,
                5_938,
                none,
                Some(26_329)
            ),
            (
                "absent, and lamports",
                "bonkswap",
                2,
                5938,
                (0, 0),
                Some(18064)
            ),
            (
                "absent, and lamports",
                "byreal",
                4,
                5_938,
                none,
                Some(33_618)
            ),
            (
                "absent, and lamports",
                "crema",
                10,
                5_938,
                (0, 0),
                Some(57_971)
            ),
            (
                "absent, and lamports",
                "deriverse",
                2,
                5_938,
                none,
                Some(13_059)
            ),
            (
                "absent, and lamports",
                "dexlab",
                10,
                5938,
                (0, 0),
                Some(53571)
            ),
            (
                "absent, and lamports",
                "dlmm-pro",
                14,
                5_938,
                none,
                Some(21_906)
            ),
            (
                "absent, and lamports",
                "fluxbeam",
                14,
                5_938,
                none,
                Some(47_284)
            ),
            (
                "absent, and lamports",
                "gavel",
                16,
                5_938,
                none,
                Some(5_283)
            ),
            (
                "absent, and lamports",
                "guacswap",
                4,
                5938,
                (0, 0),
                Some(15606)
            ),
            (
                "absent, and lamports",
                "heaven",
                10,
                3_059,
                none,
                Some(22_271)
            ),
            (
                "absent, and lamports",
                "jup-earn",
                2,
                5_935,
                none,
                Some(62_658)
            ),
            (
                "absent, and lamports",
                "manifest",
                6,
                5_938,
                none,
                Some(11_783)
            ),
            (
                "absent, and lamports",
                "memefun",
                8,
                2_754,
                none,
                Some(11_678)
            ),
            (
                "absent, and lamports",
                "meteora-damm-v1",
                10,
                5_938,
                none,
                Some(32_115)
            ),
            (
                "absent, and lamports",
                "meteora-damm-v2",
                60,
                5_938,
                none,
                Some(6_925)
            ),
            (
                "absent, and lamports",
                "meteora-dbc",
                40,
                5_938,
                none,
                Some(6_777)
            ),
            (
                "absent, and lamports",
                "meteora-dlmm",
                36,
                5_938,
                none,
                Some(10_622)
            ),
            (
                "absent, and lamports",
                "omnipair",
                4,
                5938,
                (0, 0),
                Some(33_943)
            ),
            (
                "absent, and lamports",
                "openbook-v2",
                2,
                5_938,
                none,
                Some(16_746)
            ),
            (
                "absent, and lamports",
                "orca-v1",
                4,
                5_938,
                none,
                Some(7_978)
            ),
            (
                "absent, and lamports",
                "orca-v2",
                8,
                5938,
                (0, 0),
                Some(21837)
            ),
            (
                "absent, and lamports",
                "orca-whirlpool",
                32,
                5_938,
                none,
                Some(7_600)
            ),
            (
                "absent, and lamports",
                "pancakeswap",
                10,
                5_938,
                none,
                Some(43_534)
            ),
            (
                "absent, and lamports",
                "penguin",
                6,
                5938,
                (0, 0),
                Some(24263)
            ),
            (
                "absent, and lamports",
                "pumpswap",
                22,
                5_938,
                none,
                Some(15_870)
            ),
            (
                "absent, and lamports",
                "raydium-clmm",
                6,
                5_938,
                none,
                Some(14_159)
            ),
            (
                "absent, and lamports",
                "raydium-cpmm",
                60,
                5_938,
                none,
                Some(5_077)
            ),
            (
                "absent, and lamports",
                "raydium-launchlab",
                20,
                5_938,
                none,
                Some(18_900)
            ),
            (
                "absent, and lamports",
                "raydium-v4",
                16,
                5_938,
                none,
                Some(7_690)
            ),
            (
                "absent, and lamports",
                "rise",
                12,
                3_077,
                none,
                Some(52_480)
            ),
            (
                "absent, and lamports",
                "saber",
                2,
                5_938,
                none,
                Some(91_440)
            ),
            (
                "absent, and lamports",
                "sanctum-infinity",
                20,
                5_938,
                none,
                Some(10_337)
            ),
            (
                "absent, and lamports",
                "sanctum-sols",
                4,
                5_935,
                none,
                Some(3_856)
            ),
            (
                "absent, and lamports",
                "saros",
                2,
                5938,
                (0, 0),
                Some(18240)
            ),
            (
                "absent, and lamports",
                "scale-amm",
                2,
                5_938,
                (0, 0),
                Some(29_148)
            ),
            (
                "absent, and lamports",
                "sendfun-amm",
                4,
                3_404,
                none,
                Some(6_798)
            ),
            (
                "absent, and lamports",
                "sendfun-launchpad",
                6,
                3_404,
                none,
                Some(6_710)
            ),
            (
                "absent, and lamports",
                "stabble-stable",
                10,
                5_938,
                none,
                Some(55_352)
            ),
            (
                "absent, and lamports",
                "stabble-weighted",
                22,
                5_938,
                none,
                Some(32_515)
            ),
            (
                "absent, and lamports",
                "stepn",
                2,
                5938,
                (0, 0),
                Some(22996)
            ),
            (
                "absent, and lamports",
                "token-swap",
                2,
                5938,
                (0, 0),
                Some(28046)
            ),
            (
                "absent, and lamports",
                "trends",
                6,
                3_080,
                none,
                Some(19_273)
            ),
            (
                "absent, and lamports",
                "voltr",
                2,
                5_935,
                none,
                Some(34_137)
            ),
        ],
        "by what the copy said and what the chain had, and by module: the swaps whose two \
         creations met another thing, the most they burnt over what was declared for them, \
         the swaps past their limit and the furthest, the least room of the others"
    );
}

/// Puts the token accounts of `req`'s leg in the state `before` names,
/// the trader's account of the input among them, and gives the leg.
fn put(
    bench: &mut Bench,
    pool: &dyn Pool,
    req: &LegReq,
    before: Before,
    what: &str,
) -> dad_venue::Leg {
    let leg = pool
        .leg(req, &bench.chain(), &bench.clock())
        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
    match before {
        Before::There => bench
            .create_token_accounts(&leg)
            .unwrap_or_else(|why| panic!("{what}: {why}")),
        Before::Absent => {}
        Before::Lamports => {
            for account in &leg.token_accounts {
                if bench.account(&account.address).is_some() {
                    continue;
                }
                let lamports = Stored {
                    lamports: lamports_sent(bench),
                    data: Vec::new(),
                    owner: SYSTEM_PROGRAM,
                    executable: false,
                    rent_epoch: u64::MAX,
                };
                bench.svm.set_account(account.address, lamports).unwrap();
            }
        }
    }
    leg
}

/// How many of `creations` found their account, created it, and created
/// it at an address with lamports.
fn kinds(creations: &[Creation]) -> (u32, u32, u32) {
    let count = |of: fn(&Creation) -> bool| creations.iter().filter(|c| of(c)).count() as u32;
    (
        count(|c| matches!(c, Creation::Found { .. })),
        count(|c| matches!(c, Creation::Made { .. })),
        count(|c| matches!(c, Creation::Funded { .. })),
    )
}

/// Puts the token accounts of `req`'s leg in the state `before` names.
/// The trader is given what the swap takes first: its account of the
/// input is there in every state, where the input is a token.
fn prepare(bench: &mut Bench, pool: &dyn Pool, req: &LegReq, before: Before, what: &str) {
    let side = pool.pair().side(&req.input).expect("a mint of the pool");
    if !side.native {
        let trader = bench.trader;
        bench
            .fund(&trader, &side.mint, &side.token_program, req.max_in())
            .unwrap_or_else(|why| panic!("{what}: funding the trader: {why}"));
    }
    let leg = pool
        .leg(req, &bench.chain(), &bench.clock())
        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
    match before {
        Before::There => bench
            .create_token_accounts(&leg)
            .unwrap_or_else(|why| panic!("{what}: {why}")),
        Before::Absent => {}
        Before::Lamports => {
            for account in &leg.token_accounts {
                if bench.account(&account.address).is_some() {
                    continue;
                }
                let lamports = Stored {
                    lamports: lamports_sent(bench),
                    data: Vec::new(),
                    owner: SYSTEM_PROGRAM,
                    executable: false,
                    rent_epoch: u64::MAX,
                };
                bench.svm.set_account(account.address, lamports).unwrap();
            }
        }
    }
}

/// What rent-exemption asked of a token account before it was cut.
const OLD_RESERVE: u64 = 2_039_280;

/// **A pool says whether its program syncs the account it pays wrapped
/// SOL into** ([`Pool::syncs_output`]), on every module: each swap from or
/// to the trader's wrapped SOL is run on an account that records the
/// reserve of before rent was cut. A program that syncs the account
/// writes today's there; every other leaves it, and none touches the one
/// the input is taken from.
#[test]
fn a_pool_says_when_its_program_syncs_the_account_it_pays() {
    let mut ran: BTreeMap<(&'static str, bool), u32> = BTreeMap::new();
    let mut synced: BTreeMap<&'static str, u32> = BTreeMap::new();
    for (module, venue) in modules() {
        for (name, case, fresh) in recorded(&format!("{module}-")) {
            for pool in pools(venue, &case, &fresh) {
                let pair = pool.pair();
                for side in [pair.quote, pair.base] {
                    let other = pair.other(&side.mint).unwrap();
                    let of_sol = |side: &Side| side.mint == WRAPPED_SOL_MINT && !side.native;
                    if !of_sol(&side) && !of_sol(&other) {
                        continue;
                    }
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        for (req, asked, _) in requests(&fresh, &*pool, &side.mint, mode) {
                            let what = format!("{name}: {asked} of {}, {mode:?}", side.mint);
                            let mut bench = fresh.clone();
                            prepare(&mut bench, &*pool, &req, Before::There, &what);
                            let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                            let pays = of_sol(&other);
                            let account = if pays { leg.destination } else { leg.source };
                            bench.made_at_reserve(&account, OLD_RESERVE);
                            let sent = swap(&mut bench, &*pool, &req).unwrap();
                            // A walk no transaction has the compute for.
                            if sent.limit(&*pool, &req).is_err() {
                                continue;
                            }
                            sent.ran().unwrap_or_else(|why| panic!("{what}: {why}"));
                            let changed = bench.reserve(&account) != Some(OLD_RESERVE);
                            assert_eq!(
                                changed,
                                pays && pool.syncs_output(&req.output),
                                "{what}: the reserve is {:?}",
                                bench.reserve(&account)
                            );
                            *ran.entry((module, pays)).or_default() += 1;
                            if changed {
                                *synced.entry(module).or_default() += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    println!("{ran:?}");
    assert_eq!(
        synced.into_iter().collect::<Vec<_>>(),
        [("sanctum-sols", 4), ("vault-liquid", 6)]
    );
}

/// What the swaps of one module came to, with the trader's own token
/// accounts at their costliest and as the token programs make them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Own {
    /// The swaps that ran, and those with an account under Token-2022.
    swaps: u32,
    of_token_2022: u32,
    /// The most the accounts' state cost a leg's instructions more, and
    /// of that the most the venue's program burnt more beside the calls
    /// of the token program.
    most_more: i64,
    most_read: i64,
    /// The most the venue's program burnt more beside the calls with one
    /// account alone at its costliest, the other as made; and with both,
    /// on a leg of one token account.
    most_read_alone: i64,
    most_read_of_one: i64,
    /// The least a leg declared over what its instructions burnt, with
    /// the accounts at their costliest.
    least: Option<i64>,
    /// The swaps whose leg burnt past its number there.
    past: u32,
}

/// The modules whose programs look through the account they pay into for
/// the memo it wants, hand the two accounts to a market that reads them
/// again, or read both whole more than once, and burn more there than
/// [`OWN_READ_UNITS`] counts; and OpenBook V2, whose program burns up to 49
/// for each beside the calls. Bonkswap and Guacswap also receive the
/// trader's accounts as the referrer's. stabble's programs read both
/// through Anchor's token interface, extensions and all. M Swap has each
/// dollar's own program burn and mint it, whose calls are counted here
/// with the rest.
const READ_THEM_MORE: [&str; 16] = [
    "add-decimals",
    "aldrin",
    "bonkswap",
    "crema",
    "dlmm-pro",
    "guacswap",
    "jup-earn",
    "juplend",
    "m-swap",
    "metadao",
    "meteora-dlmm",
    "openbook-v2",
    "orca-whirlpool",
    "saros-dlmm",
    "stabble-stable",
    "stabble-weighted",
];

/// The modules whose programs burn the base out of the trader's account
/// where the others transfer it: Sanctum Infinity's does of INF alone.
const BURN_THE_BASE: [&str; 13] = [
    "add-decimals",
    "bankineco",
    "helium",
    "huma",
    "hylo-exchange",
    "jup-earn",
    "sanctum-infinity",
    "sanctum-multi",
    "sanctum-single",
    "sanctum-sols",
    "solayer",
    "stake-pool",
    "voltr",
];

/// **What a burn from the trader's account at its costliest costs over what
/// `own_units` says of a transfer from it**, under SPL Token: 9 units more
/// than from the account as made, where a transfer is held to 7.
const BURNT_NOT_MOVED_UNITS: i64 = 2;

/// The modules whose programs take their fee of a sale out of the account
/// the sale was paid into, so that one call of the token program takes
/// from it: what a call from an account burns more is what theirs may.
const TAKE_THEIR_FEE_BACK: [&str; 1] = ["virtuals"];

/// **What the trader's own token accounts cost a swap at their
/// costliest, on every module.** The owner of a token account can leave
/// it, with the token program's own instructions, in states that make
/// every transfer from or to it burn more, and no leg is told: under
/// Token-2022 room made for every extension an account can take, a memo
/// wanted and the guard against a program's call switched on in either
/// order and off again, and under either program its owner its own
/// delegate and its own close authority ([`Bench::leave_own`]). The
/// costliest: the account the swap takes from with the memo first and
/// its owner its delegate for exactly what the swap takes, so that the
/// last call from it clears the delegate; the one it pays into with the
/// guard first; each with the room and its owner its close authority
/// ([`Bench::costliest_own`]; `tests/pumpswap.rs` measures the others).
/// The close authority costs no call of the token program anything, and
/// the venue's program that reads the account burns more for it.
///
/// Every recorded pool of every module is swapped on as in the first
/// proof, each way and in each mode, with the leg's token accounts
/// there: as the token programs make them, the account the swap takes
/// from at its costliest, the one it pays into, and both, the leg built
/// on each. Each swap pays its quote and takes no more than it says.
/// Each call of the token program from the account, or to it, burns no
/// more than [`dad_token::compute::own_units`] says for that way over
/// the same call with the account as made, the last from the account no
/// more than that and [`cleared_units`]; and what the two accounts cost
/// a leg is no more than those calls' numbers, the clearing once and
/// [`OWN_READ_UNITS`] for each account, but on the modules whose
/// programs read them more. By module, what the state cost a leg at
/// the most, what the venue's program burnt more beside the calls, and
/// how far under its number a leg burnt at the least, are pinned: no leg
/// burns past it. So is what the program burnt more beside the calls
/// with one account alone at its costliest, and on a leg of one
/// account.
#[test]
fn a_leg_declares_what_the_traders_own_accounts_burn_at_their_costliest() {
    let mut seen: BTreeMap<&'static str, Own> = BTreeMap::new();
    for (module, venue) in modules() {
        for (name, case, fresh) in recorded(&format!("{module}-")) {
            for pool in pools(venue, &case, &fresh) {
                let pair = pool.pair();
                for (input, mode) in [
                    (pair.quote.mint, Mode::ExactIn),
                    (pair.base.mint, Mode::ExactIn),
                    (pair.quote.mint, Mode::ExactOut),
                    (pair.base.mint, Mode::ExactOut),
                ] {
                    for (req, asked, pays) in requests(&fresh, &*pool, &input, mode) {
                        let what = format!("{name}: {asked} of {input}, {mode:?}");
                        let mut made = fresh.clone();
                        prepare(&mut made, &*pool, &req, Before::There, &what);
                        let leg = pool
                            .leg(&req, &made.chain(), &made.clock())
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                        // The swap on `bench`: how far under its number
                        // the leg burnt, what it burnt, each call of the
                        // token program, and what it took from the
                        // trader's account. None where `dad-tx` lets no
                        // such walk through.
                        let run = |bench: &mut Bench, how: &str| {
                            let sent = swap(bench, &*pool, &req)
                                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                            sent.limit(&*pool, &req).ok()?;
                            let ran = sent
                                .ran()
                                .unwrap_or_else(|why| panic!("{what}, {how}: {why}"));
                            if !pair.side(&req.output).unwrap().native {
                                assert_eq!(
                                    ran.outcome.token_delta(&ran.leg.destination),
                                    i128::from(pays),
                                    "{what}, {how}: received"
                                );
                            }
                            let mut took = 0;
                            if !pair.side(&req.input).unwrap().native {
                                let lost = -ran.outcome.token_delta(&ran.leg.source);
                                assert!(lost <= i128::from(req.max_in()), "{what}, {how}: took");
                                took = u64::try_from(lost).unwrap();
                            }
                            let burnt = i64::try_from(ran.leg_units()).unwrap();
                            Some((
                                i64::from(ran.leg.compute_units) - burnt,
                                burnt,
                                ran.outcome.token_calls(),
                                took,
                            ))
                        };
                        let Some((_, plain, as_made, taken)) = run(&mut made.clone(), "as made")
                        else {
                            continue;
                        };
                        // What each call burnt more than as made.
                        let more = |calls: &[(Address, u64)], how: &str| -> Vec<i64> {
                            assert_eq!(calls.len(), as_made.len(), "{what}, {how}: the calls");
                            calls
                                .iter()
                                .zip(&as_made)
                                .map(|(call, made)| call.1 as i64 - made.1 as i64)
                                .filter(|more| *more != 0)
                                .collect()
                        };
                        let a_token_account = |key: &Address| {
                            made.account(key)
                                .is_some_and(|held| is_token_program(&held.owner))
                        };
                        // One account at a time, then both.
                        let mut term = 0i64;
                        let mut accounts = 0i64;
                        let mut read_alone = 0i64;
                        for (from, key, mint) in [
                            (true, leg.source, req.input),
                            (false, leg.destination, req.output),
                        ] {
                            if !a_token_account(&key) {
                                continue;
                            }
                            accounts += 1;
                            let side = pair.side(&mint).unwrap();
                            let own = i64::from(
                                own_units(
                                    &made.account(&mint).unwrap().data,
                                    &side.token_program,
                                    from || TAKE_THEIR_FEE_BACK.contains(&module),
                                )
                                .unwrap(),
                            );
                            let burnt =
                                from && BURN_THE_BASE.contains(&module) && mint == pair.base.mint;
                            let own = own + if burnt { BURNT_NOT_MOVED_UNITS } else { 0 };
                            // The account the swap takes from is allowed
                            // exactly what it takes: its last call clears
                            // the delegate, once.
                            let (first, allowed, cleared) = if from {
                                (8, taken, i64::from(cleared_units(&side.token_program)))
                            } else {
                                (11, u64::MAX, 0)
                            };
                            let mut left = made.clone();
                            left.leave_own(&key, first, Some(allowed), true, true)
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            let how = format!("from {from}");
                            let (_, alone, calls, _) = run(&mut left, &how).unwrap();
                            let calls = more(&calls, &how);
                            read_alone = read_alone.max(alone - plain - calls.iter().sum::<i64>());
                            for (at, call) in calls.iter().enumerate() {
                                let most = own + if at + 1 == calls.len() { cleared } else { 0 };
                                assert!(*call <= most, "{what}, {how}: a call {call} more, {most}");
                                term += own;
                            }
                            term += if calls.is_empty() { 0 } else { cleared };
                        }
                        term += accounts * i64::from(OWN_READ_UNITS);
                        let mut left = made.clone();
                        left.costliest_own(&leg, taken)
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        let (under, burnt, calls, _) = run(&mut left, "both").unwrap();
                        let cost = burnt - plain;
                        let read = cost - more(&calls, "both").iter().sum::<i64>();
                        if !READ_THEM_MORE.contains(&module) {
                            assert!(cost <= term, "{what}: the accounts cost {cost}, {term}");
                        }
                        let entry = seen.entry(module).or_default();
                        entry.swaps += 1;
                        entry.of_token_2022 += u32::from(
                            [&pair.base, &pair.quote]
                                .iter()
                                .any(|side| !side.native && side.token_program != TOKEN_PROGRAM),
                        );
                        entry.most_more = entry.most_more.max(cost);
                        entry.most_read = entry.most_read.max(read);
                        entry.most_read_alone = entry.most_read_alone.max(read_alone);
                        if accounts == 1 {
                            entry.most_read_of_one = entry.most_read_of_one.max(read);
                        }
                        if entry.least.is_none_or(|least| under < least) {
                            println!(
                                "{what}: the least under its number at the costliest so far, \
                                 {under}, the accounts {cost} of it"
                            );
                            entry.least = Some(under);
                        }
                        entry.past += u32::from(under < 0);
                    }
                }
            }
        }
    }
    for (module, own) in &seen {
        println!("{module}: {own:?}");
    }
    let alone: Vec<_> = seen
        .iter()
        .map(|(module, own)| (*module, own.most_read_alone, own.most_read_of_one))
        .collect();
    // `OWN_READ_UNITS` bounds the two accounts together, as a leg counts
    // them (58 at the most, above): one account alone costs some
    // programs more than it, up to 43, which no leg counting one account
    // by it meets. Those legs, Pump.fun's on a curve quoted in SOL, burn
    // no more than 15 there.
    assert_eq!(
        alone,
        [
            ("add-decimals", 53, 0),
            ("aldrin", 53, 0),
            ("archer", 12, 0),
            ("bankineco", 14, 0),
            ("bonkswap", 26, 0),
            ("boop-fun", 13, 13),
            ("byreal", 28, 0),
            ("crema", 56, 0),
            ("deriverse", 0, 0),
            ("dexlab", 2, 0),
            ("dlmm-pro", 134, 0),
            ("fluxbeam", 2, 0),
            ("gavel", 0, 0),
            ("guacswap", 98, 0),
            ("heaven", 43, 0),
            ("helium", 26, 0),
            ("huma", 26, 0),
            ("hylo-exchange", 12, 0),
            ("jup-earn", 299, 0),
            ("juplend", 312, 0),
            ("m-swap", 212, 0),
            ("manifest", 2, 0),
            ("memefun", 2, 0),
            ("metadao", 49, 0),
            ("meteora-damm-v1", 31, 0),
            ("meteora-damm-v2", 2, 0),
            ("meteora-dbc", 17, 0),
            ("meteora-dlmm", 125, 0),
            ("moonit", 12, 12),
            ("omnipair", 13, 0),
            ("openbook-v2", 49, 0),
            ("orca-v1", 0, 0),
            ("orca-v2", 0, 0),
            ("orca-whirlpool", 214, 0),
            ("pancakeswap", 28, 0),
            ("penguin", 0, 0),
            ("perena", 14, 0),
            ("pumpfun", 17, 15),
            ("pumpswap", 17, 0),
            ("raydium-clmm", 32, 0),
            ("raydium-cpmm", 17, 0),
            ("raydium-launchlab", 17, 0),
            ("raydium-v4", 15, 0),
            ("rise", 17, 0),
            ("saber", 0, 0),
            ("sanctum-infinity", 0, 0),
            ("sanctum-multi", 0, 0),
            ("sanctum-single", 0, 0),
            ("sanctum-sols", 0, 0),
            ("saros", 0, 0),
            ("saros-dlmm", 188, 0),
            ("scale-amm", 14, 0),
            ("sendfun-amm", 2, 0),
            ("sendfun-launchpad", 2, 0),
            ("solayer", 12, 0),
            ("stabble-clmm", 26, 0),
            ("stabble-stable", 273, 0),
            ("stabble-weighted", 273, 0),
            ("stableswap", 14, 0),
            ("stake-pool", 0, 0),
            ("stepn", 0, 0),
            ("token-swap", 0, 0),
            ("trends", 15, 0),
            ("vault-liquid", 13, 0),
            ("virtuals", 13, 0),
            ("voltr", 15, 0),
            ("xorca", 0, 0),
        ],
        "by module: what the venue's program burnt more beside the calls with one account \
         alone at its costliest, the other as made, at the most; and with both on a leg of one \
         token account"
    );
    let seen: Vec<_> = seen
        .into_iter()
        .map(|(module, own)| {
            (
                module,
                (own.swaps, own.of_token_2022),
                own.most_more,
                own.most_read,
                own.least.unwrap(),
                own.past,
            )
        })
        .collect();
    // Meteora DBC's, Pump.fun's and Raydium LaunchLab's legs, which
    // declare what their swaps burn, count the accounts as PumpSwap's do:
    // without it, 14 swaps of Meteora DBC and one of Raydium LaunchLab
    // burnt past their number, by up to 179 and 150 units. Pump.fun's
    // own numbers carry a hundred units over the most measured, and its
    // own proof holds what the accounts cost to what its leg declares for
    // them (`tests/pumpfun.rs`). So do Meteora DAMM v2's and Raydium
    // CLMM's, whose recorded pools leave them room here: the swaps that
    // set their own numbers come closer, and without the count past
    // (`the_swap_that_set_each_number_comes_a_hundred_under_it` of each).
    let perena = perena_headroom();
    assert_eq!(
        seen,
        [
            ("add-decimals", (16, 0), 115, 106, 2_834, 0),
            ("aldrin", (16, 0), 112, 106, 12_217, 0),
            ("archer", (4, 0), 30, 24, 14_852, 0),
            ("bankineco", (16, 12), 208, 26, 9_865, 0),
            ("bonkswap", (12, 0), 58, 52, 251, 0),
            ("boop-fun", (14, 0), 20, 13, 1_133, 0),
            ("byreal", (16, 8), 382, 48, 15_231, 0),
            ("crema", (42, 0), 118, 112, 24_274, 0),
            ("deriverse", (4, 0), 6, 0, 2_808, 0),
            ("dexlab", (30, 20), 607, 4, 26_205, 0),
            ("dlmm-pro", (31, 4), 425, 149, 10_784, 0),
            ("fluxbeam", (36, 24), 336, 2, 22_577, 0),
            ("gavel", (40, 0), 6, 0, 1_524, 0),
            ("guacswap", (12, 0), 202, 196, 230, 0),
            ("heaven", (20, 20), 362, 56, 6_344, 0),
            ("helium", (4, 0), 48, 39, 42_515, 0),
            ("huma", (8, 0), 48, 39, 9_212, 0),
            ("hylo-exchange", (22, 0), 37, 24, 14_567, 0),
            ("jup-earn", (42, 6), 496, 314, 18_280, 0),
            ("juplend", (24, 6), 388, 325, 48_068, 0),
            ("m-swap", (80, 80), 242, 242, 30_828, 0),
            ("manifest", (12, 4), 336, 2, 4_657, 0),
            ("memefun", (14, 14), 336, 2, 901, 0),
            ("metadao", (16, 0), 104, 98, 722, 0),
            ("meteora-damm-v1", (28, 0), 61, 56, 14_890, 0),
            ("meteora-damm-v2", (128, 32), 336, 2, 3_530, 0),
            ("meteora-dbc", (100, 24), 366, 32, 36, 0),
            ("meteora-dlmm", (106, 39), 416, 140, 2_107, 0),
            ("moonit", (48, 0), 19, 12, 2_097, 0),
            ("omnipair", (28, 0), 33, 26, 13_102, 0),
            ("openbook-v2", (18, 0), 104, 98, 8_581, 0),
            ("orca-v1", (12, 0), 6, 0, 4_019, 0),
            ("orca-v2", (24, 0), 6, 0, 9_980, 0),
            ("orca-whirlpool", (79, 23), 503, 227, 2_216, 0),
            ("pancakeswap", (20, 14), 382, 48, 23_781, 0),
            ("penguin", (12, 0), 6, 0, 11_234, 0),
            ("perena", (56, 32), 360, 26, perena.costliest, 0),
            ("pumpfun", (58, 58), 961, 32, 612, 0),
            ("pumpswap", (76, 62), 961, 32, 722, 0),
            ("raydium-clmm", (32, 14), 389, 55, 2_732, 0),
            ("raydium-cpmm", (204, 48), 637, 34, 155, 0),
            ("raydium-launchlab", (60, 32), 637, 34, 8_819, 0),
            ("raydium-v4", (48, 0), 36, 30, 3_631, 0),
            ("rise", (27, 27), 214, 32, 4_297, 0),
            ("saber", (20, 0), 6, 0, 10_715, 0),
            ("sanctum-infinity", (40, 0), 9, 0, 4_966, 0),
            ("sanctum-multi", (6, 0), 14, 0, 5_421, 0),
            ("sanctum-single", (6, 0), 14, 0, 5_491, 0),
            ("sanctum-sols", (8, 0), 9, 0, 883, 0),
            ("saros", (16, 0), 6, 0, 8_598, 0),
            ("saros-dlmm", (38, 10), 477, 201, 8_106, 0),
            ("scale-amm", (12, 4), 360, 26, 11_155, 0),
            ("sendfun-amm", (8, 8), 336, 2, 175, 0),
            ("sendfun-launchpad", (10, 10), 336, 2, 260, 0),
            ("solayer", (19, 0), 33, 24, 6_625, 0),
            ("stabble-clmm", (24, 0), 53, 46, 19_155, 0),
            ("stabble-stable", (124, 56), 622, 288, 16_834, 0),
            ("stabble-weighted", (103, 2), 349, 286, 14_106, 0),
            ("stableswap", (20, 16), 631, 28, 6_128, 0),
            ("stake-pool", (17, 0), 14, 0, 4_552, 0),
            ("stepn", (16, 0), 6, 0, 10_617, 0),
            ("token-swap", (16, 0), 6, 0, 11_543, 0),
            ("trends", (10, 10), 362, 28, 1_445, 0),
            ("vault-liquid", (6, 0), 32, 26, 12_242, 0),
            ("virtuals", (18, 0), 37, 26, 240, 0),
            ("voltr", (24, 4), 362, 28, 10_771, 0),
            ("xorca", (2, 0), 6, 0, 1_986, 0),
        ],
        "by module: the swaps, those of a mint under Token-2022; what the accounts at their \
         costliest cost a leg at the most, and of it the venue's program beside the calls; \
         how far under its number a leg burnt at the least; the legs past it"
    );
}

/// **The modules held here are the modules of the repository**: the
/// folders of `venues/`, but `_template`, the module to copy. A module
/// added without this proof fails here.
#[test]
fn every_module_of_the_repository_is_held() {
    let venues = Path::new(env!("CARGO_MANIFEST_DIR")).join("../venues");
    let mut folders: Vec<String> = std::fs::read_dir(&venues)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.path().join("Cargo.toml").is_file())
        .map(|entry| entry.file_name().into_string().unwrap())
        .filter(|name| !name.starts_with('_'))
        .collect();
    folders.sort();
    let held: Vec<&str> = modules().iter().map(|(name, _)| *name).collect();
    assert_eq!(
        held, folders,
        "the modules held, and the folders of venues/"
    );
    // And each is the module of its folder: its cases open under it.
    for (module, venue) in modules() {
        let (_, case, bench) = recorded(&format!("{module}-")).remove(0);
        assert!(!pools(venue, &case, &bench).is_empty(), "{module}");
    }
}
