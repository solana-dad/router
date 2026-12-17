# Contributing

Thank you for taking the time. This page says how a change gets in. A
new protocol has its own guide, [adding a protocol](docs/add-a-protocol.md),
which this page does not repeat.

## Before a change

- **Small changes** (a fix, a test, a page) go straight to a pull
  request.
- **A new protocol, or a change to the contract** (`crates/venue`, the
  wire, the `swap` program): open an issue first and say what and why.
  A change to the contract moves every module, and a new protocol is a
  number assigned for ever.
- **A vulnerability** is never an issue: see [SECURITY](SECURITY.md).

## Making the change

- One change per pull request, one concern per commit.
- The checks are one command, `checks/gate.sh`; it is what the pull
  request's checks run. While you work, the tests of the crates you
  touch are enough: `cargo test -p <crate>`, `cargo clippy -p <crate>
  --all-targets -- -D warnings`, and the bench or the perf workspace
  where you touch them (`--manifest-path conformance/Cargo.toml`,
  `--manifest-path perf/Cargo.toml`).
- **The cleanup pass**, `python3 checks/cleanup.py`, reports what a review
  would ask to remove or rewrite: public items nothing uses, code repeated
  in two places, notes to self and code left in comments, dependencies
  never used, and clippy's lints of slow paths, unstable logic and
  pointless code ([the list](checks/cleanup-lints.txt)). With
  `--repeat 3 --crates <a,b>` it runs those crates' tests three times and
  names a test that fails in some runs only. A change adds no finding; one
  kept on purpose goes into `checks/cleanup-accepted.txt` with its reason.
- **No new dependency** without asking in the issue first: the gate holds
  the direct dependencies of every workspace to the lists in `checks/`,
  and their licences to [the policy](checks/deny.toml).
- **No `unsafe`.** Every crate forbids it at its root.
- A behaviour changed is a test changed with it, which fails without the
  change.
- The documentation is part of the change: a page that says what the
  code no longer does is a defect.

## Sign-off

Every commit carries a `Signed-off-by:` line with your name and email,
which `git commit -s` writes. It says you wrote the change or have the
right to submit it under the repository's licence, as the
[Developer Certificate of Origin](https://developercertificate.org/)
words it. There is no other agreement to sign: the licence, Apache-2.0,
already covers what you contribute (its section 5).

## The review

A maintainer reads every pull request. For a new protocol the review
starts from [the list in the guide](docs/add-a-protocol.md#8-what-the-review-reads),
which the pull request template carries. A review asks for changes in
the pull request; a change pushed to it is read again.

`.github/CODEOWNERS` names who reviews each folder. Whoever adds a
protocol may be named for its folder once it is merged.

## The checks on a pull request

The checks of [the workflow](.github/workflows/checks.yml) run on every
pull request: the gate on Linux (build, formatting, lints, tests, the
conformance proofs against each venue's real program, the counts, the
dependency lists and their licences), the registry numbers held to the
base branch, the links of the documentation, a short run of the wire's
fuzz targets, and the pure crates built on macOS and Windows.

A pull request from a fork runs on GitHub's runners, with no secret.

## After the merge

Merging a protocol does not put it in front of users by itself: it goes
from experimental to stable and then has its row written on chain
([from merged to live](docs/add-a-protocol.md#9-from-merged-to-live)).

## Releases

- The crates follow [semantic versioning](https://semver.org/); while a
  crate is under `1.0`, a minor version may break its interface.
- [CHANGELOG.md](CHANGELOG.md) says what changed in each release, under
  *Unreleased* until one is cut.
- The minimum Rust version is the toolchain `rust-toolchain.toml` pins,
  which every crate states as its `rust-version`; raising it is a change
  of its own, in the changelog.
- The crates are on [crates.io](https://crates.io/crates/dad-router), each
  at a version of its own: a release publishes those that changed since
  the last, with a minor version where the crate, or one whose types it
  shows, broke its interface, and a patch version otherwise.

## Support

Best effort. The maintainers read issues and pull requests and answer
when they can; there is no promise of a response time.
