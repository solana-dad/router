//! Each twin fails the check its wrong is caught by, in that check's own
//! words, and passes the others: it is wrong in one way. Its honest venue
//! passes all three on the same pool. A wrong its venue's account gives
//! no way to tell (a pair named wrong by a curve that names none) passes:
//! the check is red only where the account could say.

use dad_testkit::accounts::{address, Chain};
use dad_testkit::curve::{CurveSpec, CurveState};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::walk::WalkSpec;
use dad_testkit::{exact_in, Check, KitCurve, KitVaults, KitWalk, Wrong, CLOCK};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{check, Address, Candidate, Venue, Walk};

const TRADER: Address = address("a trader");
const OTHER: Address = address("another wallet");
const COIN: Address = address("a coin");
const DOLLAR: Address = address("a dollar");
const POOL: Address = address("a pool");

/// An atom, which no swap fills once its fee is taken, and amounts whose
/// quotes point to the pool's price.
const LADDER: [u64; 5] = [1, 999, 10_000_000, 100_000_000, 2_000_000_000];

/// A pool to hold twins on: its chain, what it is opened from, and the
/// swap the descriptor's check is asked with.
struct Scene {
    chain: Chain,
    at: Candidate,
    input: Address,
    amount: u64,
}

/// What the check `wrong` is caught by says of `venue`'s pool.
fn verdict(venue: &dyn Venue, scene: &Scene, check: Check) -> Result<(), String> {
    let chain = &scene.chain;
    let pool = venue.open(&scene.at, chain).map_err(|r| r.to_string())?;
    match check {
        Check::Descriptor => {
            let req = exact_in(&*pool, chain, &CLOCK, scene.input, scene.amount, TRADER)
                .map_err(|r| r.to_string())?;
            check::descriptor(venue, &*pool, &req, &OTHER, chain, &CLOCK)
        }
        Check::Bytes => check::bytes(venue, &*pool, chain, &CLOCK),
        Check::Spot => {
            check::spot(&*pool, &scene.input, &LADDER, Walk::WIDEST, chain, &CLOCK).map(|_| ())
        }
    }
}

/// Every twin of a venue against its honest venue, on `scene`, under the
/// three checks: a wrong of `caught` fails its own check, in its words,
/// and passes the others (`check::descriptor` holds a pool's bytes too,
/// and fails a wrong of them in the same words); a wrong not in `caught`
/// passes all three. How many were red under their own check.
fn twins(
    honest: &dyn Venue,
    twin: impl Fn(Wrong) -> Box<dyn Venue>,
    caught: &[Wrong],
    scene: &Scene,
) -> usize {
    let name = honest.info().name;
    let checks = [Check::Descriptor, Check::Bytes, Check::Spot];
    for check in checks {
        verdict(honest, scene, check).unwrap_or_else(|e| panic!("{name}, {check:?}: {e}"));
    }
    let mut red = 0;
    for wrong in Wrong::ALL {
        let twin = twin(wrong);
        assert_eq!(
            twin.info().id,
            honest.info().id,
            "a twin stands where its venue does"
        );
        for check in checks {
            let own = check == wrong.check();
            let through = check == Check::Descriptor && wrong.check() == Check::Bytes;
            let fails = caught.contains(&wrong) && (own || through);
            match verdict(&*twin, scene, check) {
                Err(e) if fails => {
                    assert!(
                        wrong.caught_in(&e),
                        "{name}, {wrong:?}, {check:?}: caught, but not for it: {e}"
                    );
                    red += usize::from(own);
                }
                Ok(()) if fails => panic!("{name}, {wrong:?}: {check:?} passes the twin"),
                Err(e) => panic!("{name}, {wrong:?} is wrong under {check:?} too: {e}"),
                Ok(()) => {}
            }
        }
    }
    red
}

#[test]
fn each_twin_of_the_curve_fails_its_check() {
    let spec = CurveSpec {
        coin: COIN,
        state: CurveState {
            real_quote: 6_250_000_000,
            ..CurveState::LAUNCH
        },
    };
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let scene = Scene {
        chain,
        at: spec.candidate(),
        input: WRAPPED_SOL_MINT,
        amount: 1_000_000_000,
    };
    let red = twins(
        &dad_testkit::KIT_CURVE,
        |wrong| Box::new(KitCurve::twin(wrong)),
        &KitCurve::TWINS,
        &scene,
    );
    assert_eq!(red, 7);
    // A sale is caught too: pinned nowhere, quoted pinned nowhere, and
    // paid to its signer alone.
    let sale = Scene {
        input: COIN,
        amount: 100_000_000_000,
        ..scene
    };
    for wrong in [
        Wrong::PinsElsewhere,
        Wrong::QuotesElsewhere,
        Wrong::PaysTheTrader,
    ] {
        let e = verdict(&KitCurve::twin(wrong), &sale, Check::Descriptor).unwrap_err();
        assert!(wrong.caught_in(&e), "{wrong:?}: {e}");
    }
}

#[test]
fn each_twin_of_the_vaults_fails_its_check() {
    let spec = VaultsSpec::new(POOL, COIN, DOLLAR, [1_000_000_000_000, 4_000_000_000_000]);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let scene = Scene {
        chain,
        at: spec.candidate(),
        input: DOLLAR,
        amount: 1_000_000,
    };
    let red = twins(
        &dad_testkit::KIT_VAULTS,
        |wrong| Box::new(KitVaults::twin(wrong)),
        &KitVaults::TWINS,
        &scene,
    );
    assert_eq!(red, 11);
}

#[test]
fn each_twin_of_the_walk_fails_its_check() {
    let spec = WalkSpec::new(POOL, COIN, DOLLAR);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let scene = Scene {
        chain,
        at: spec.candidate(),
        input: DOLLAR,
        amount: 1_000_000,
    };
    let red = twins(
        &dad_testkit::KIT_WALK,
        |wrong| Box::new(KitWalk::twin(wrong)),
        &KitWalk::TWINS,
        &scene,
    );
    assert_eq!(red, 11);
}

/// A pool derived from its coin is found without a scan: a twin that
/// scans nothing passes on it, and fails on a pool of the same venue that
/// is not derived (above).
#[test]
fn a_pool_derived_from_its_coin_needs_no_scan() {
    let spec = VaultsSpec::canonical(COIN, [1_000_000_000, 1_000_000_000]);
    let mut chain = Chain::new();
    spec.put(&mut chain);
    let scene = Scene {
        chain,
        at: Candidate::of_mint(spec.key, COIN),
        input: COIN,
        amount: 1_000_000,
    };
    verdict(&KitVaults::twin(Wrong::NoScan), &scene, Check::Bytes).unwrap();
}
