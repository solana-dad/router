//! **The proof of a new build, held to its words on the bench.**
//!
//! - A copy of Moonit's proved build with bytes no loader reads written,
//!   another hash and the same program, deployed at a later slot: the
//!   guard holds the venue unverified on it; the differential runs every
//!   recorded case's trades on both builds and finds nothing that
//!   differs, so the tool's lines name the build for the module's list
//!   and the line that accepts it; accepted, the venue is routed again.
//! - Another program's build deployed in Moonit's place: the trades
//!   differ, and the first are named.

use dad_conformance::case::sha256;
use dad_conformance::proof::{each_recorded, programs_dir};
use dad_conformance::prove::{
    equivalent_lines, hex, rebuilt, trades, unread_bytes, upgrade, verdict, Said, Tally, Verdict,
};
use dad_venue::{Address, Venue};
use dad_venue_moonit::MODULE;
use dad_verify::image::{self, Holder};
use dad_verify::{Guard, Origin, Status, Subject, Why, Written};

/// The proved build of Moonit's program, as its first case names it, and
/// the slot of its deploy.
fn proved() -> (Vec<u8>, u64) {
    let program = MODULE.info().program;
    let (_, case, _) = each_recorded("moonit-").next().expect("a case");
    let named = case.programs[&program];
    (
        named.executable(&programs_dir()).expect("held"),
        named.deployed_slot,
    )
}

/// The upgradeable loader's data account for `code` deployed at `slot`.
fn data_account(code: &[u8], slot: u64) -> Vec<u8> {
    let mut data = 3u32.to_le_bytes().to_vec();
    data.extend_from_slice(&slot.to_le_bytes());
    data.resize(image::PROGRAM_DATA_HEADER, 0);
    data.extend_from_slice(code);
    data
}

/// The differential of every recorded case of Moonit, `code` in place of
/// the proved build.
fn differential(code: &[u8]) -> Tally {
    let program = MODULE.info().program;
    let mut tally = Tally::default();
    for (name, case, old) in each_recorded("moonit-") {
        let new = upgrade(&old, &case, &program, code).expect("deployed");
        trades(&MODULE, &name, &case, &old, &new, 7, &mut tally);
    }
    tally
}

/// **A copy of the proved build, deployed at a later slot, is
/// `equivalent` and resumes**: eight bytes between two of the ELF's loaded
/// segments, which no loader reads, written; the guard, told of the
/// deploy at a later slot, holds the venue unverified on its hash; the
/// differential finds every trade done alike on both builds, the build
/// line and the accept line are printed; the accept taken, the venue is
/// accepted (red: the differential that runs no trade, or one that
/// compares nothing, seen below).
#[test]
fn a_copy_of_the_proved_build_deployed_later_is_equivalent_and_resumes() {
    let program = MODULE.info().program;
    let (code, slot) = proved();
    let unread = unread_bytes(&code).expect("bytes no loader reads");
    assert_eq!(unread.len(), 8, "{unread:?}");
    let copy = rebuilt(&code, 0x5a).expect("a copy");
    assert_eq!(copy.len(), code.len());
    assert_ne!(sha256(&copy), sha256(&code));
    assert!(image::read(Holder::Program, &copy).is_ok(), "an executable");

    // The guard: the proved build, then the copy deployed later.
    let guard = Guard::new(vec![Subject::of_venue(MODULE.info())], &[]);
    let key = image::program_data(&program).expect("its data account");
    let deploy = |code: &[u8], at: u64| match guard.written(
        &key,
        at,
        Some(data_account(code, at).into()),
        Origin::Feed,
    ) {
        Written::Marked(Some(mark)) => assert!(guard.hashed(mark.hash())),
        other => panic!("{other:?}"),
    };
    deploy(&code, slot);
    assert_eq!(guard.status(0), Status::Verified);
    let later = slot + 1_000_000;
    deploy(&copy, later);
    assert!(matches!(
        guard.status(0),
        Status::Unverified(u) if u.why == Why::Build && u.sha256 == Some(sha256(&copy)) && u.slot == later
    ));

    let tally = differential(&copy);
    println!("{tally:?}");
    assert_eq!(tally.differences, 0, "{:?}", tally.differing);
    assert_eq!((tally.cases, tally.trades > 100), (9, true), "{tally:?}");
    let said = Said::of_tally(&tally);
    assert_eq!(
        verdict(&[("trades:moonit".into(), Some(said.clone()))]),
        Verdict::Equivalent
    );
    let lines = equivalent_lines(&program, &sha256(&copy), later, &said.counts);
    println!("{lines}");
    assert!(lines.contains(&format!(
        "ProgramBuild::new(Address::from_str_const(\"{program}\"), \"{}\",",
        hex(&sha256(&copy))
    )));
    let accept = lines
        .lines()
        .find_map(|l| l.strip_prefix("accept: "))
        .expect("the accept line");
    let accepted = dad_conformance::prove::unhex(accept).expect("a hash");
    assert!(guard.accept(&[accepted]));
    assert_eq!(guard.status(0), Status::Accepted);
}

/// **A build that answers otherwise `differs`**: Raydium V4's build
/// deployed in Moonit's place, every trade the proved build runs is
/// answered otherwise, and the first are named (red: a differential that
/// compares nothing).
#[test]
fn another_build_in_the_programs_place_differs() {
    let (_, case, _) = each_recorded("raydium-v4-").next().expect("a case");
    let v4: Address = dad_venue_raydium_v4::MODULE.info().program;
    let other = case.programs[&v4]
        .executable(&programs_dir())
        .expect("held");
    let tally = differential(&other);
    println!("{tally:?}");
    assert!(tally.differences > 0 && tally.differences == tally.trades - tally.refused);
    assert!(!tally.differing.is_empty());
    let said = Said::of_tally(&tally);
    assert!(matches!(
        verdict(&[("trades:moonit".into(), Some(said))]),
        Verdict::Differs(first) if first.len() > 1
    ));
}
