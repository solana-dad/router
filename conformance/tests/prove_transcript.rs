//! **A bench runs a new build in place of a proved one, and writes down
//! every transaction it sends**: what the proof of a new build runs each
//! module's own proofs through, twice. A file of its own: the two
//! variables are read once a process.

use dad_conformance::case::cases;
use dad_conformance::case::sha256;
use dad_conformance::proof::{cases_dir, programs_dir, quote, request, swap};
use dad_conformance::prove::{hex, read_transcript, rebuilt, TRANSCRIPT, UPGRADE};
use dad_conformance::route::{Market, SWAP_CASE};
use dad_venue::{Mode, Venue, Walk};
use dad_venue_moonit::MODULE;

/// **The new build runs where `DAD_CONFORMANCE_UPGRADE` names it, and each
/// transaction is a line of the transcript**: the copy of Moonit's proved
/// build, in a programs' folder of its own beside the case's others, is
/// the code the bench's program data holds; a swap sent on it is the
/// transcript's last line, its answer `ok`; and so on a route's bench,
/// where Moonit's case is put after the `swap` program's (red: the case's
/// build loaded whatever the variable says, or nothing written down).
#[test]
fn a_bench_runs_the_new_build_and_writes_down_what_it_sends() {
    let program = MODULE.info().program;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/prove-transcript");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // No bench is made before the variables are set: each is read once.
    let all = cases(&cases_dir(), "moonit-").unwrap();
    let swap_case = cases(&cases_dir(), SWAP_CASE).unwrap();
    for (_, case) in all.iter().chain(&swap_case) {
        for named in case.programs.values() {
            std::fs::copy(named.file(&programs_dir()), named.file(&dir)).unwrap();
        }
    }
    // And the `swap` program as its source builds it, which a bench runs.
    let source = format!("{}.so", hex(&dad_conformance::prove::swap_source_build()));
    std::fs::copy(programs_dir().join(&source), dir.join(&source)).unwrap();
    let proved = all[0].1.programs[&program]
        .executable(&programs_dir())
        .unwrap();
    let copy = rebuilt(&proved, 0x5a).unwrap();
    std::fs::write(dir.join(format!("{}.so", hex(&sha256(&copy)))), &copy).unwrap();
    let transcript = dir.join("transcript.txt");
    std::env::set_var("DAD_CONFORMANCE_PROGRAMS", &dir);
    std::env::set_var(UPGRADE, format!("{program}={}", hex(&sha256(&copy))));
    std::env::set_var(TRANSCRIPT, &transcript);

    // The first case with a swap the module builds: a buy where its curve
    // takes one, else a sale.
    let key = dad_verify::image::program_data(&program).unwrap();
    let sent = all.iter().find_map(|(name, case)| {
        let mut bench = dad_conformance::Bench::new(case, &dir).expect("the bench");
        let data = bench.account(&key).expect("its program data").data;
        assert_eq!(
            &data[dad_verify::image::PROGRAM_DATA_HEADER..][..copy.len()],
            &copy[..],
            "{name}: the copy runs"
        );
        let (pool_key, _) = case
            .accounts
            .iter()
            .find(|(_, a)| MODULE.info().role(&a.owner, &a.data) == Some(dad_venue::Role::Pool))?;
        let pool = MODULE
            .open(&dad_venue::Candidate::account(*pool_key), &bench.chain())
            .ok()?;
        let pair = pool.pair();
        [pair.quote.mint, pair.base.mint]
            .into_iter()
            .find_map(|input| {
                let quoted = quote(
                    &bench,
                    &*pool,
                    &input,
                    1_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST,
                )
                .ok()?;
                let req = request(
                    &bench,
                    &*pool,
                    &input,
                    1_000_000,
                    quoted.amount.saturating_sub(1),
                    Mode::ExactIn,
                );
                swap(&mut bench, &*pool, &req).ok()
            })
    });
    let sent = sent.expect("a leg");
    assert!(sent.outcome.is_ok(), "{:?}", sent.outcome);
    let lines = read_transcript(&std::fs::read_to_string(&transcript).unwrap()).unwrap();
    let last = lines.last().expect("written down");
    assert_eq!(last.seen.answer, "ok");
    assert!(last.thread.contains("writes_down"), "{}", last.thread);

    // A route's bench: the `swap` program's case first, Moonit's put on
    // it after.
    let market = Market::of(&[SWAP_CASE, &all[0].0]);
    let data = market.bench.account(&key).expect("its program data").data;
    assert_eq!(
        &data[dad_verify::image::PROGRAM_DATA_HEADER..][..copy.len()],
        &copy[..],
        "a route's bench runs the copy"
    );
}
