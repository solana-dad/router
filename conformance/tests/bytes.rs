//! **What every module reads of a pool's account before it opens it, on
//! every pool of every recorded case.**
//!
//! A caller puts a pool between its two mints when its account is
//! written ([`Venue::names`]), learns that it stopped ([`Venue::trading`])
//! and finds it from a mint it does not derive ([`Venue::scan`]), from the
//! account's bytes alone. Each pool of each case is held here to the pool
//! its module opens from that account, with every account of the case
//! held, at the case's clock (`dad_venue::check::bytes`): its pair in its
//! order, its vaults, no quote either way where its bytes stop it, a scan
//! of each mint it carries that finds it where it is not derived.
//!
//! What the check cannot tell from the bytes is pinned here, case by case:
//! which pools the bytes stop, and which trade by their bytes and are
//! still `inactive` for the clock or another account.

use dad_conformance::proof::recorded;
use dad_conformance::spot::pools;
use dad_venue::{check, Clock, Mode, Pool, Query, Refusal, Role, Venue, Walk};

/// What the pools of a module's cases said of themselves, together.
#[derive(Debug, Default, PartialEq, Eq)]
struct Said {
    /// The pools held to the check.
    pools: u32,
    /// The pools whose account names their pair, and the vaults named.
    named: u32,
    vaults: u32,
    /// The cases whose pool its bytes stop.
    stopped: Vec<String>,
    /// The cases whose pool trades by its bytes and is `inactive` either
    /// way for the clock or another account, each with the reason.
    held_back: Vec<(String, &'static str)>,
}

/// Why a quote of 1,000 atoms of `input` is `inactive`, if it is.
fn inactive(
    pool: &dyn Pool,
    accounts: &dyn dad_venue::Accounts,
    clock: &Clock,
) -> Option<&'static str> {
    let pair = pool.pair();
    [pair.base.mint, pair.quote.mint]
        .into_iter()
        .find_map(|input| {
            match pool.quote(&Query {
                accounts,
                clock,
                input,
                amount: 1_000,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            }) {
                Err(Refusal::Inactive(why)) => Some(why),
                _ => None,
            }
        })
}

/// Every pool of the cases named `prefix…`, held to the check, and what
/// each said.
fn said(prefix: &str, venue: &dyn Venue) -> Said {
    let mut all = Said::default();
    for (name, case, bench) in recorded(prefix) {
        for pool in pools(venue, &case, &bench) {
            let pool = pool.unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
            let (chain, clock) = (bench.chain(), bench.clock());
            check::bytes(venue, &*pool, &chain, &clock)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            let data = &case.accounts[&pool.key()].data;
            all.pools += 1;
            if let Some(named) = venue.names(Role::Pool, data) {
                all.named += 1;
                all.vaults += named.vaults.iter().flatten().count() as u32;
            }
            let why = inactive(&*pool, &chain, &clock);
            match (venue.trading(Role::Pool, data), why) {
                (Some(false), _) => all.stopped.push(name.clone()),
                (Some(true), Some(why)) => all.held_back.push((name.clone(), why)),
                _ => {}
            }
        }
    }
    all
}

fn names(cases: &[&str]) -> Vec<String> {
    cases.iter().map(|case| case.to_string()).collect()
}

/// The SOL/USDC market names both mints and both vaults, and trades.
#[test]
fn bonkswap() {
    assert_eq!(
        said("bonkswap-", &dad_venue_bonkswap::MODULE),
        Said {
            pools: 4,
            named: 4,
            vaults: 8,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn dexlab() {
    assert_eq!(
        said("dexlab-", &dad_venue_dexlab::MODULE),
        Said {
            pools: 9,
            named: 9,
            vaults: 18,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn guacswap() {
    assert_eq!(
        said("guacswap-", &dad_venue_guacswap::MODULE),
        Said {
            pools: 3,
            named: 3,
            vaults: 6,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn manifest() {
    assert_eq!(
        said("manifest-", &dad_venue_manifest::MODULE),
        Said {
            pools: 3,
            named: 3,
            vaults: 6,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// Every market names both mints and both vaults, and trades: what stops
/// one is on the clock.
#[test]
fn openbook_v2() {
    assert_eq!(
        said("openbook-v2-", &dad_venue_openbook_v2::MODULE),
        Said {
            pools: 5,
            named: 5,
            vaults: 10,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// Every pool names its coin and SOL with their vaults, SOL's the
/// config's; none of the recorded pools is stopped or held back.
#[test]
fn heaven() {
    assert_eq!(
        said("heaven-", &dad_venue_heaven::MODULE),
        Said {
            pools: 5,
            named: 5,
            vaults: 10,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A pair names both mints. Its vaults are addresses its program derives
/// from the pair's own, which its bytes do not hold.
#[test]
fn omnipair() {
    assert_eq!(
        said("omnipair-", &dad_venue_omnipair::MODULE),
        Said {
            pools: 7,
            named: 7,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// Every pool names its two mints and their vaults, the empty one too.
#[test]
fn aldrin() {
    assert_eq!(
        said("aldrin-", &dad_venue_aldrin::MODULE),
        Said {
            pools: 5,
            named: 5,
            vaults: 10,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// Every pool names its two mints and their vaults, the one with no
/// liquidity too.
#[test]
fn crema() {
    assert_eq!(
        said("crema-", &dad_venue_crema::MODULE),
        Said {
            pools: 6,
            named: 6,
            vaults: 12,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// Every pool names its two mints, and its vaults by the addresses its
/// bytes derive. Two have an account of the fees that is not there.
#[test]
fn scale_amm() {
    assert_eq!(
        said("scale-amm-", &dad_venue_scale_amm::MODULE),
        Said {
            pools: 5,
            named: 5,
            vaults: 10,
            stopped: Vec::new(),
            held_back: ["scale-amm-no-fee-account", "scale-amm-unsold"]
                .map(|name| {
                    (
                        name.to_string(),
                        "a token account the fees go to is not there",
                    )
                })
                .to_vec(),
        }
    );
}

/// A curve does not name its mint, and only the complete one is stopped.
#[test]
fn pumpfun() {
    assert_eq!(
        said("pumpfun-", &dad_venue_pumpfun::MODULE),
        Said {
            pools: 12,
            named: 0,
            vaults: 0,
            stopped: names(&["pumpfun-complete"]),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn pumpswap() {
    assert_eq!(
        said("pumpswap-", &dad_venue_pumpswap::MODULE),
        Said {
            pools: 14,
            named: 14,
            vaults: 28,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// The SOL/USDC market names both mints and both vaults, and trades.
#[test]
fn archer() {
    assert_eq!(
        said("archer-", &dad_venue_archer::MODULE),
        Said {
            pools: 1,
            named: 1,
            vaults: 2,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A curve names its coin and not SOL, and only the graduated one is
/// stopped.
#[test]
fn boop_fun() {
    assert_eq!(
        said("boop-fun-", &dad_venue_boop_fun::MODULE),
        Said {
            pools: 5,
            named: 0,
            vaults: 0,
            stopped: names(&["boop-fun-graduated"]),
            held_back: Vec::new(),
        }
    );
}

/// A curve names its coin and not SOL, and none is ever stopped.
#[test]
fn memefun() {
    assert_eq!(
        said("memefun-", &dad_venue_memefun::MODULE),
        Said {
            pools: 4,
            named: 0,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A DAO's account names both mints and both vaults of its pool.
#[test]
fn metadao() {
    assert_eq!(
        said("metadao-", &dad_venue_metadao::MODULE),
        Said {
            pools: 5,
            named: 5,
            vaults: 10,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A market names both mints and the vault of its collateral, the coin being
/// minted and burnt, and trades.
#[test]
fn rise() {
    assert_eq!(
        said("rise-", &dad_venue_rise::MODULE),
        Said {
            pools: 7,
            named: 7,
            vaults: 7,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A pool names both mints and both vaults, and trades.
#[test]
fn sendfun_amm() {
    assert_eq!(
        said("sendfun-amm-", &dad_venue_sendfun_amm::MODULE),
        Said {
            pools: 2,
            named: 2,
            vaults: 4,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A curve names both mints and both vaults, and trades.
#[test]
fn sendfun_launchpad() {
    assert_eq!(
        said("sendfun-launchpad-", &dad_venue_sendfun_launchpad::MODULE),
        Said {
            pools: 3,
            named: 3,
            vaults: 6,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A curve names its coin and not SOL; one that moved to its pool is stopped.
#[test]
fn trends() {
    assert_eq!(
        said("trends-", &dad_venue_trends::MODULE),
        Said {
            pools: 4,
            named: 0,
            vaults: 0,
            stopped: names(&["trends-migrated"]),
            held_back: Vec::new(),
        }
    );
}

/// A curve names its coin and not VIRTUAL; one that never opened and one that moved to its pool are stopped.
#[test]
fn virtuals() {
    assert_eq!(
        said("virtuals-", &dad_venue_virtuals::MODULE),
        Said {
            pools: 5,
            named: 0,
            vaults: 0,
            stopped: names(&["virtuals-moved", "virtuals-unlaunched"]),
            held_back: Vec::new(),
        }
    );
}

/// A pool trades by its bytes: the decay fee is off, and nothing in the
/// account stops a swap before the walk.
#[test]
fn byreal() {
    assert_eq!(
        said("byreal-", &dad_venue_byreal::MODULE),
        Said {
            pools: 2,
            named: 2,
            vaults: 4,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A pool with its swaps off would be stopped, and none recorded is; one
/// that opens at a point is open.
#[test]
fn dlmm_pro() {
    assert_eq!(
        said("dlmm-pro-", &dad_venue_dlmm_pro::MODULE),
        Said {
            pools: 9,
            named: 9,
            vaults: 18,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A pool trades by its bytes: its swaps are on. Its vaults are the
/// market's, which no pool names.
#[test]
fn juplend() {
    assert_eq!(
        said("juplend-", &dad_venue_juplend::MODULE),
        Said {
            pools: 4,
            named: 4,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A pool trades by its bytes: its swaps are on.
#[test]
fn pancakeswap() {
    assert_eq!(
        said("pancakeswap-", &dad_venue_pancakeswap::MODULE),
        Said {
            pools: 3,
            named: 3,
            vaults: 6,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn saros_dlmm() {
    assert_eq!(
        said("saros-dlmm-", &dad_venue_saros_dlmm::MODULE),
        Said {
            pools: 7,
            named: 7,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn stabble_clmm() {
    assert_eq!(
        said("stabble-clmm-", &dad_venue_stabble_clmm::MODULE),
        Said {
            pools: 5,
            named: 5,
            vaults: 10,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// The instrument names both mints. The vaults live on the two token
/// accounts the pool reads when it opens, not in the instrument.
#[test]
fn deriverse() {
    assert_eq!(
        said("deriverse-", &dad_venue_deriverse::MODULE),
        Said {
            pools: 1,
            named: 1,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// The program has no status: every pool trades by its bytes.
#[test]
fn fluxbeam() {
    assert_eq!(
        said("fluxbeam-", &dad_venue_fluxbeam::MODULE),
        Said {
            pools: 11,
            named: 11,
            vaults: 22,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A pool with no LP shares is stopped by its bytes; the others trade.
/// Each names its two vaults, which its quotes do not read.
#[test]
fn gavel() {
    assert_eq!(
        said("gavel-", &dad_venue_gavel::MODULE),
        Said {
            pools: 6,
            named: 6,
            vaults: 12,
            stopped: names(&["gavel-empty"]),
            held_back: Vec::new(),
        }
    );
}

/// The pool that waits for its time, and the one whose vault is frozen,
/// trade by their bytes.
#[test]
fn raydium_v4() {
    assert_eq!(
        said("raydium-v4-", &dad_venue_raydium_v4::MODULE),
        Said {
            pools: 9,
            named: 9,
            vaults: 18,
            stopped: Vec::new(),
            held_back: vec![
                (
                    "raydium-v4-frozen-vault".to_string(),
                    "a vault of the pool is frozen"
                ),
                (
                    "raydium-v4-not-open".to_string(),
                    "the pool is not open yet"
                ),
            ],
        }
    );
}

#[test]
fn raydium_cpmm() {
    assert_eq!(
        said("raydium-cpmm-", &dad_venue_raydium_cpmm::MODULE),
        Said {
            pools: 26,
            named: 26,
            vaults: 52,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn raydium_clmm() {
    assert_eq!(
        said("raydium-clmm-", &dad_venue_raydium_clmm::MODULE),
        Said {
            pools: 5,
            named: 5,
            vaults: 10,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn meteora_damm_v2() {
    assert_eq!(
        said("meteora-damm-v2-", &dad_venue_meteora_damm_v2::MODULE),
        Said {
            pools: 16,
            named: 16,
            vaults: 32,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A curve does not name its quote mint, and the four that completed are
/// stopped by their bytes as by their config's threshold.
#[test]
fn meteora_dbc() {
    assert_eq!(
        said("meteora-dbc-", &dad_venue_meteora_dbc::MODULE),
        Said {
            pools: 18,
            named: 0,
            vaults: 0,
            stopped: names(&[
                "meteora-dbc-migrated",
                "meteora-dbc-migrated-damm-v1",
                "meteora-dbc-migrated-fixed-fee",
                "meteora-dbc-migrated-token-quote",
            ]),
            held_back: Vec::new(),
        }
    );
}

/// A curve names its coin and not SOL, and only the one past its
/// threshold is stopped.
#[test]
fn moonit() {
    assert_eq!(
        said("moonit-", &dad_venue_moonit::MODULE),
        Said {
            pools: 9,
            named: 0,
            vaults: 0,
            stopped: names(&["moonit-complete"]),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn orca_whirlpool() {
    assert_eq!(
        said("orca-whirlpool-", &dad_venue_orca_whirlpool::MODULE),
        Said {
            pools: 10,
            named: 10,
            vaults: 20,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// A curve names its pair and both its vaults, and the two that migrated
/// are stopped by their bytes.
#[test]
fn raydium_launchlab() {
    assert_eq!(
        said("raydium-launchlab-", &dad_venue_raydium_launchlab::MODULE),
        Said {
            pools: 11,
            named: 11,
            vaults: 22,
            stopped: names(&[
                "raydium-launchlab-migrated",
                "raydium-launchlab-migrated-xstock"
            ]),
            held_back: Vec::new(),
        }
    );
}

/// The pair made with its creator's key opens at a point: it trades by
/// its bytes and is not open yet at the case's clock.
#[test]
fn meteora_dlmm() {
    assert_eq!(
        said("meteora-dlmm-", &dad_venue_meteora_dlmm::MODULE),
        Said {
            pools: 15,
            named: 15,
            vaults: 30,
            stopped: Vec::new(),
            held_back: vec![(
                "meteora-dlmm-not-open".to_string(),
                "the pair is not open yet"
            )],
        }
    );
}

/// A pool holds no token account of its mints, only shares of their
/// vaults: it names both mints and no vault, and its quotes read two
/// token accounts of each mint, the vault's and the protocol's. Both
/// depeg pools' cached prices had expired at their slots: that is the
/// clock's, and they trade by their bytes.
#[test]
fn meteora_damm_v1() {
    assert_eq!(
        said("meteora-damm-v1-", &dad_venue_meteora_damm_v1::MODULE),
        Said {
            pools: 7,
            named: 7,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn orca_v1() {
    assert_eq!(
        said("orca-v1-", &dad_venue_orca_v1::MODULE),
        Said {
            pools: 4,
            named: 4,
            vaults: 8,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn orca_v2() {
    assert_eq!(
        said("orca-v2-", &dad_venue_orca_v2::MODULE),
        Said {
            pools: 7,
            named: 7,
            vaults: 14,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn penguin() {
    assert_eq!(
        said("penguin-", &dad_venue_penguin::MODULE),
        Said {
            pools: 4,
            named: 4,
            vaults: 8,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn saros() {
    assert_eq!(
        said("saros-", &dad_venue_saros::MODULE),
        Said {
            pools: 5,
            named: 5,
            vaults: 10,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn stepn() {
    assert_eq!(
        said("stepn-", &dad_venue_stepn::MODULE),
        Said {
            pools: 4,
            named: 4,
            vaults: 8,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn token_swap() {
    assert_eq!(
        said("token-swap-", &dad_venue_token_swap::MODULE),
        Said {
            pools: 6,
            named: 6,
            vaults: 12,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// The paused pool says so in its bytes; the others trade.
#[test]
fn saber() {
    assert_eq!(
        said("saber-", &dad_venue_saber::MODULE),
        Said {
            pools: 7,
            named: 7,
            vaults: 14,
            stopped: names(&["saber-paused"]),
            held_back: Vec::new(),
        }
    );
}

/// Every pool trades; their tokens sit in a vault the pools share, which
/// says nothing of a pool's balances.
#[test]
fn stabble_stable() {
    assert_eq!(
        said("stabble-stable-", &dad_venue_stabble_stable::MODULE),
        Said {
            pools: 31,
            named: 31,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// Every pool trades, an empty one too; the vault is shared, as the
/// stable pools' is.
#[test]
fn stabble_weighted() {
    assert_eq!(
        said("stabble-weighted-", &dad_venue_stabble_weighted::MODULE),
        Said {
            pools: 28,
            named: 28,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn bankineco() {
    assert_eq!(
        said("bankineco-", &dad_venue_bankineco::MODULE),
        Said {
            pools: 4,
            named: 4,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn helium() {
    assert_eq!(
        said("helium-", &dad_venue_helium::MODULE),
        Said {
            pools: 2,
            named: 2,
            vaults: 2,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn huma() {
    assert_eq!(
        said("huma-", &dad_venue_huma::MODULE),
        Said {
            pools: 2,
            named: 2,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn hylo_exchange() {
    assert_eq!(
        said("hylo-exchange-", &dad_venue_hylo_exchange::MODULE),
        Said {
            pools: 11,
            named: 11,
            vaults: 11,
            stopped: Vec::new(),
            // As old as the leveraged token alone is minted on; the first a
            // second from it.
            held_back: [
                ("cbbtc", dad_venue_hylo_exchange::PRICE_ENDS),
                (
                    "hype",
                    "Pyth's price is too old or too wide for the program"
                ),
                (
                    "onyc",
                    "Pyth's price is too old or too wide for the program"
                ),
                ("sol", "Pyth's price is too old or too wide for the program"),
            ]
            .map(|(of, why)| (format!("hylo-exchange-{of}"), why))
            .to_vec(),
        }
    );
}

/// The program's one account trades whatever its bytes say, and names no
/// vault: what it holds is M, which is of no pair.
#[test]
fn m_swap() {
    assert_eq!(
        said("m-swap-", &dad_venue_m_swap::MODULE),
        Said {
            pools: 10,
            named: 10,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn jup_earn() {
    assert_eq!(
        said("jup-earn-", &dad_venue_jup_earn::MODULE),
        Said {
            pools: 7,
            named: 7,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn perena() {
    assert_eq!(
        said("perena-", &dad_venue_perena::MODULE),
        Said {
            pools: 8,
            named: 8,
            vaults: 16,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn sanctum_infinity() {
    assert_eq!(
        said("sanctum-infinity-", &dad_venue_sanctum_infinity::MODULE),
        Said {
            pools: 7,
            named: 7,
            vaults: 7,
            stopped: Vec::new(),
            held_back: vec![
                (
                    "sanctum-infinity-closed".to_string(),
                    "the pool takes no more of the token"
                ),
                (
                    "sanctum-infinity-stale".to_string(),
                    "the token's stake pool has not counted its stake this epoch"
                ),
            ],
        }
    );
}

#[test]
fn sanctum_multi() {
    assert_eq!(
        said("sanctum-multi-", &dad_venue_sanctum_multi::MODULE),
        Said {
            pools: 2,
            named: 2,
            vaults: 0,
            stopped: Vec::new(),
            held_back: vec![(
                "sanctum-multi-deposits-only".to_string(),
                "a swap this way wants the signature of the pool's authority"
            )],
        }
    );
}

#[test]
fn sanctum_single() {
    assert_eq!(
        said("sanctum-single-", &dad_venue_sanctum_single::MODULE),
        Said {
            pools: 4,
            named: 4,
            vaults: 0,
            stopped: names(&["sanctum-single-signed"]),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn sanctum_sols() {
    assert_eq!(
        said("sanctum-sols-", &dad_venue_sanctum_sols::MODULE),
        Said {
            pools: 2,
            named: 2,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn solayer() {
    assert_eq!(
        said("solayer-", &dad_venue_solayer::MODULE),
        Said {
            pools: 5,
            named: 5,
            vaults: 5,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn stableswap() {
    assert_eq!(
        said("stableswap-", &dad_venue_stableswap::MODULE),
        Said {
            pools: 6,
            named: 6,
            vaults: 12,
            stopped: Vec::new(),
            held_back: vec![
                (
                    "stableswap-cash-usdc".to_string(),
                    "the pair's fee this way is not one the program swaps at"
                ),
                (
                    "stableswap-cash-usdt".to_string(),
                    "the pair's fee this way is not one the program swaps at"
                )
            ],
        }
    );
}

#[test]
fn stake_pool() {
    assert_eq!(
        said("stake-pool-", &dad_venue_stake_pool::MODULE),
        Said {
            pools: 5,
            named: 5,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn vault_liquid() {
    assert_eq!(
        said("vault-liquid-", &dad_venue_vault_liquid::MODULE),
        Said {
            pools: 5,
            named: 5,
            vaults: 5,
            stopped: names(&["vault-liquid-disabled"]),
            held_back: vec![(
                "vault-liquid-stale".to_string(),
                "the stake is not counted this epoch"
            )],
        }
    );
}

#[test]
fn voltr() {
    assert_eq!(
        said("voltr-", &dad_venue_voltr::MODULE),
        Said {
            pools: 7,
            named: 7,
            vaults: 7,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

#[test]
fn xorca() {
    assert_eq!(
        said("xorca-", &dad_venue_xorca::MODULE),
        Said {
            pools: 1,
            named: 0,
            vaults: 0,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}

/// Nothing in a wrapper's bytes stops it; the wrapped token has no vault.
#[test]
fn add_decimals() {
    assert_eq!(
        said("add-decimals-", &dad_venue_add_decimals::MODULE),
        Said {
            pools: 4,
            named: 4,
            vaults: 4,
            stopped: Vec::new(),
            held_back: Vec::new(),
        }
    );
}
