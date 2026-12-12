//! **The oracle names the tier that lost a planted route.** On made-up
//! markets whose best route lies just outside one of the tiers' cuts (the
//! fifty middles of two steps, the twenty-five neighbours of three, four
//! steps where a shorter route is served), the oracle finds that route by
//! its own walk of every path and compares it with what the search
//! served. Past the middles and past the neighbours, the search's look at
//! every middle finds the route too: nothing is lost and both pay the
//! same. Four steps where three are served stays lost, and the oracle
//! names that tier. And on a market drawn from a seed it says what it
//! found.

#![forbid(unsafe_code)]

use std::process::Command;

/// The lines `dad-router-oracle` prints for `args`.
fn oracle(args: &[&str]) -> Vec<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_dad-router-oracle"))
        .args(args)
        .output()
        .expect("the oracle runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("text")
        .lines()
        .map(str::to_string)
        .collect()
}

/// The line of a planted case.
fn case<'a>(lines: &'a [String], name: &str) -> &'a str {
    lines
        .iter()
        .find(|line| line.starts_with(&format!("{name}: ")))
        .unwrap_or_else(|| panic!("no line for {name}: {lines:?}"))
}

/// What the search and the oracle paid, as a line says it.
fn paid(line: &str) -> (u64, u64) {
    let number = |after: &str| -> u64 {
        let at = line.find(after).expect(after) + after.len();
        line[at..]
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|n| n.parse().ok())
            .expect("a number")
    };
    (number("the search "), number("the oracle "))
}

#[test]
fn the_oracle_names_the_tier_that_lost_a_planted_route() {
    let lines = oracle(&["planted"]);
    assert_eq!(lines.len(), 4, "{lines:?}");

    // The look at every middle finds what lies past the tiers' cuts.
    for name in [
        "inside the middles",
        "past the middles",
        "past the neighbours",
    ] {
        let line = case(&lines, name);
        assert!(line.contains("not lost"), "{line}");
        let (search, found) = paid(line);
        assert_eq!(search, found, "{line}");
    }

    let four = case(&lines, "four steps");
    assert!(
        four.contains("lost by the tier four steps: looked at only where no route of three steps or fewer is served"),
        "{four}"
    );
    let (search, found) = paid(four);
    assert!(found > search * 15, "{four}");
}

/// **On a market drawn from a seed**, the oracle answers every ask, says
/// how many the search lost and by which tier, and the same twice.
#[test]
fn on_a_drawn_market_the_oracle_counts_the_losses_by_tier() {
    let args = ["sample", "--seed", "7", "--asks", "120"];
    let lines = oracle(&args);
    let head = &lines[0];
    assert!(head.contains("asks on") && head.ends_with("lost"), "{head}");
    assert_eq!(lines.get(1).map(String::as_str), Some("by tier:"));
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("two steps through neighbours, by the sides")),
        "{lines:?}"
    );
    assert_eq!(oracle(&args), lines);
    // A flag it does not know is refused.
    let out = Command::new(env!("CARGO_BIN_EXE_dad-router-oracle"))
        .args(["sample", "--speed", "3"])
        .output()
        .unwrap();
    assert!(!out.status.success());
}
