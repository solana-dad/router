//! **The stake pool module against its program**, on each of its three
//! deploys.
//!
//! Every recorded pool (of many validators and of one, with a fee each way
//! or none, a referral, a way that wants a signature, a token of
//! Token-2022, an account of fees that is closed) is opened by the module
//! from the bench's accounts. The module quotes, builds, and the program
//! runs what it built with a slippage of zero: a quote one atom above what
//! the program pays reverts, one atom below fails the comparison. SOL is
//! the trader's own lamports either way, held to the lamport by
//! `proof::holds`.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, names, one_atom_short, quote, recorded, request, swap, unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Candidate, Info, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_stake_pool::accounts::{at_stake, StakePool};
use dad_venue_stake_pool::Deploy;

/// The deploys, each with its cases.
const DEPLOYS: [(&str, &Deploy); 3] = [
    ("stake-pool-", &dad_venue_stake_pool::MODULE),
    ("sanctum-single-", &dad_venue_sanctum_single::MODULE),
    ("sanctum-multi-", &dad_venue_sanctum_multi::MODULE),
];

/// The program's own errors: an output under its minimum; a pool that has
/// not counted its stake this epoch; a withdrawal past the reserve.
const EXCEEDED_SLIPPAGE: u32 = 39;
const OUT_OF_DATE: u32 = 17;
const TOO_LARGE: u32 = 35;

/// Where a pool keeps the epoch it last counted its stake in.
const EPOCH_AT: usize = 274;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The pool whose token withholds a fee of its transfers: the module does
/// not price it.
const WITHHOLDS: &str = "sanctum-single-token-2022";

/// The amounts a pool is asked for, each way.
const LADDER: [u64; 7] = [
    1,
    2,
    1_000,
    1_000_000,
    1_000_000_000,
    33_333_333_333,
    500_000_000_000,
];

/// A case of one of the deploys, and its bench.
struct Recorded {
    deploy: &'static Deploy,
    name: String,
    case: Case,
    fresh: Bench,
}

fn cases() -> Vec<Recorded> {
    DEPLOYS
        .into_iter()
        .flat_map(|(prefix, deploy)| {
            recorded(prefix)
                .into_iter()
                .map(move |(name, case, fresh)| Recorded {
                    deploy,
                    name,
                    case,
                    fresh,
                })
        })
        .collect()
}

impl Recorded {
    /// The pool of the case: the one account of it that is a pool.
    fn key(&self) -> Address {
        let info = self.deploy.info();
        let mut pools = self
            .case
            .accounts
            .iter()
            .filter(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
            .map(|(key, _)| *key);
        let pool = pools.next().expect("a case with no pool");
        assert_eq!(pools.next(), None, "a case with two pools");
        pool
    }

    fn state(&self) -> StakePool {
        StakePool::decode(&self.case.accounts[&self.key()].data).unwrap()
    }

    /// The case's pool, opened from `bench` as it is now.
    fn open(&self, bench: &Bench) -> Arc<dyn Pool> {
        let key = self.key();
        self.deploy
            .open(&Candidate::account(key), &bench.chain())
            .unwrap_or_else(|refusal| panic!("{}: {refusal}", self.name))
    }

    /// The lamports the pool's reserve can pay, and those of them the
    /// module counts.
    fn reserve(&self) -> (u64, u64) {
        let state = self.state();
        let data = |key: &Address| &self.case.accounts[key].data[..];
        let staked = at_stake(data(&state.validators)).unwrap();
        let reserve = &self.case.accounts[&state.reserve];
        let size = reserve.data.len();
        let rent = self.fresh.svm.minimum_balance_for_rent_exemption(size);
        (
            reserve.lamports - rent,
            state.lamports.saturating_sub(staked),
        )
    }

    /// The mints a swap of the pool may give: a way that wants a signature
    /// trades for neither ([`a_way_that_wants_a_signature`]).
    fn ways(&self) -> Vec<Address> {
        let pair = self.open(&self.fresh).pair();
        let state = self.state();
        [
            (pair.quote.mint, state.deposit_authority),
            (pair.base.mint, state.withdraw_authority),
        ]
        .into_iter()
        .filter(|(_, signs)| signs.is_none())
        .map(|(input, _)| input)
        .collect()
    }
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for r in cases() {
        let pool = r.open(&r.fresh);
        let pair = pool.pair();
        for input in r.ways() {
            let what = format!("{}: {input}", r.name);
            let reads = pool.reads(&input, Walk::WIDEST, &r.fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&r.case, &r.fresh, reads), [], "{what}: read");
            assert!(pair.has(&input));
            for who in 0..WALLETS {
                let bench = r.fresh.as_wallet(who);
                let req = request(&bench, &*pool, &input, 1_000, 1, Mode::ExactIn);
                let leg = pool
                    .leg(&req, &bench.chain(), &bench.clock())
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                let keys = names(&leg);
                named += keys.len();
                assert_eq!(
                    unaccounted(&r.case, &bench, keys),
                    [],
                    "{what}: wallet {who}: named"
                );
            }
        }
    }
    println!("COUNT accounts read {read}, named {named}");
    assert_eq!((read, named), (21, 2_272), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool: the destination receives the quote, the
/// source loses the amount, and the same swap asked for one atom more is
/// refused by the program for its limit. Where the module has no number,
/// the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut over) = (0, 0, 0);
    // The swaps that burnt more than a fifth under what their leg
    // declares, and those that burnt more than it: none.
    let mut short = Vec::new();
    for r in cases() {
        let pool = r.open(&r.fresh);
        for input in r.ways() {
            for amount in LADDER {
                let what = format!("{}: {amount} of {input}", r.name);
                match quote(
                    &r.fresh,
                    &*pool,
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                ) {
                    Ok(quoted) => {
                        assert_eq!(quoted.fee_mint, pool.pair().base.mint, "{what}");
                        let mut bench = r.fresh.clone();
                        let req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        // A deposit that pays its referrer has no limit.
                        if input != pool.pair().quote.mint
                            || !pool.requires_swap_program(&input, Mode::ExactIn)
                        {
                            one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
                                .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        }
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| {
                                panic!("{what}: quoted {}: {why}", quoted.amount)
                            });
                        holds(&bench, &r.case, &*pool, &req, &ran, (amount, quoted.amount))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        let units = ran.leg_units();
                        let declared = u64::from(ran.leg.compute_units);
                        if declared * 5 < units * 6 {
                            short.push(format!("{what}: burnt {units} of the {declared} declared"));
                        }
                        println!("{what}: {} out, burnt {units} of {declared}", quoted.amount);
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let mut bench = r.fresh.clone();
                        let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                        let why = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .err();
                        let Some(why) = why else {
                            // Paid out of lamports of the reserve's that
                            // the module does not count.
                            let state = r.state();
                            let worth = u128::from(amount) * u128::from(state.lamports)
                                / u128::from(state.supply);
                            assert!(
                                input == state.mint && worth <= u128::from(r.reserve().0),
                                "{what}: the module has no price and the program ran it"
                            );
                            over += 1;
                            continue;
                        };
                        println!("{what}: refused by both: {why}");
                        refused += 1;
                    }
                    Err(Refusal::Unsupported(_)) if r.name == WITHHOLDS => {}
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!("COUNT ran {ran_all}, refused {refused}, of lamports not counted {over}");
    assert_eq!(
        short,
        Vec::<String>::new(),
        "swaps whose declaration is off"
    );
    assert_eq!(
        (ran_all, refused, over),
        (74, 45, 0),
        "swaps to the atom, refused by both, paid out of what is not counted"
    );
}

/// **A deposit for another wallet pays that wallet**, and a withdrawal for
/// one is not built: its SOL is the signer's own; and what the descriptor
/// says of the venue holds on it.
#[test]
fn a_deposit_for_another_wallet_pays_that_wallet() {
    const AMOUNT: u64 = 1_000_000_000;
    let (mut paid_all, mut declined) = (0, 0);
    for r in cases() {
        let pool = r.open(&r.fresh);
        let pair = pool.pair();
        for input in r.ways() {
            let what = format!("{}: {input} for another wallet", r.name);
            let deposit = input == pair.quote.mint;
            assert_eq!(
                r.deploy.info().pays_another_wallet(&pair, &input),
                deposit,
                "{what}"
            );
            let Ok(quoted) = quote(
                &r.fresh,
                &*pool,
                &input,
                AMOUNT,
                Mode::ExactIn,
                Walk::WIDEST,
            ) else {
                continue;
            };
            let pays = quoted.amount;
            let mut bench = r.fresh.clone();
            let mut req = request(&bench, &*pool, &input, AMOUNT, pays, Mode::ExactIn);
            check::descriptor(
                r.deploy,
                &*pool,
                &req,
                &ANOTHER,
                &r.fresh.chain(),
                &r.fresh.clock(),
            )
            .unwrap_or_else(|why| panic!("{what}: {why}"));
            req.recipient = ANOTHER;
            if !deposit {
                let leg = pool.leg(&req, &bench.chain(), &bench.clock());
                assert!(leg.is_err(), "{what}");
                declined += 1;
                continue;
            }
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &r.case, &*pool, &req, &ran, (AMOUNT, pays))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let paid = ran.outcome.tokens[&ran.leg.destination]
                .1
                .unwrap_or_else(|| panic!("{what}: the destination is no token account"));
            assert_eq!((paid.owner, paid.amount), (ANOTHER, pays), "{what}");
            paid_all += 1;
        }
    }
    println!("COUNT for another wallet {paid_all}, declined {declined}");
    assert_eq!((paid_all, declined), (8, 3), "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's, to the lamport (`holds`).
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    const AMOUNT: u64 = 1_000_000_000;
    let mut ran_all = 0;
    for r in cases() {
        let pool = r.open(&r.fresh);
        for input in r.ways() {
            let Ok(quoted) = quote(
                &r.fresh,
                &*pool,
                &input,
                AMOUNT,
                Mode::ExactIn,
                Walk::WIDEST,
            ) else {
                continue;
            };
            let what = format!("{}: {input}, another payer", r.name);
            let mut bench = r.fresh.clone();
            bench.payer = wallet(3);
            let req = request(&bench, &*pool, &input, AMOUNT, quoted.amount, Mode::ExactIn);
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &r.case, &*pool, &req, &ran, (AMOUNT, quoted.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            ran_all += 1;
        }
    }
    println!("COUNT another payer {ran_all}");
    assert_eq!(ran_all, 11, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program swaps, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let mut ran_all = 0;
    for r in cases() {
        let pool = r.open(&r.fresh);
        for input in r.ways() {
            let (built_for, written) = (9_000_000, 2_000_000);
            let what = format!("{}: {written} of {input} over {built_for}", r.name);
            let ask = |amount| {
                quote(
                    &r.fresh,
                    &*pool,
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                )
            };
            let (Ok(_), Ok(other)) = (ask(built_for), ask(written)) else {
                continue;
            };
            let mut bench = r.fresh.clone();
            let req = request(&bench, &*pool, &input, built_for, 1, Mode::ExactIn);
            let ran = with_input(&mut bench, &*pool, &req, written)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &r.case, &*pool, &req, &ran, (written, other.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            ran_all += 1;
        }
    }
    println!("COUNT written {ran_all}");
    assert_eq!(ran_all, 12, "legs run with another input");
}

/// `bench` with `bytes` written at `at` of the account `key`.
fn written(bench: &Bench, key: &Address, at: usize, bytes: &[u8]) -> Bench {
    let mut bench = bench.clone();
    let mut account = bench.account(key).unwrap();
    account.data[at..at + bytes.len()].copy_from_slice(bytes);
    bench.svm.set_account(*key, account).unwrap();
    bench
}

/// The program's answer to a swap of `amount` built on `fresh` and run on
/// `bench`.
fn program_answers(
    fresh: &Bench,
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
) -> Result<(), String> {
    let mut bench = bench.clone();
    let req = request(fresh, pool, input, amount, 1, Mode::ExactIn);
    let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
    let side = pool.pair().side(input).unwrap();
    let trader = bench.trader;
    if !side.native {
        bench
            .fund(&trader, input, &side.token_program, amount)
            .unwrap();
    }
    bench.run(&leg).map(|_| ())
}

fn says(why: &Result<(), String>, code: u32) -> bool {
    matches!(why, Err(why) if why.contains(&format!("{code:#x}")) || why.contains(&code.to_string()))
}

/// **A pool that has not counted its stake this epoch trades for
/// neither**, each way.
#[test]
fn a_pool_of_another_epoch_is_refused_by_both() {
    let mut refused = 0;
    for r in cases() {
        let before = r.state().epoch - 1;
        let bench = written(&r.fresh, &r.key(), EPOCH_AT, &before.to_le_bytes());
        let (built, pool) = (r.open(&r.fresh), r.open(&bench));
        for input in r.ways() {
            let what = format!("{}: {input}", r.name);
            let answer = quote(
                &bench,
                &*pool,
                &input,
                1_000_000,
                Mode::ExactIn,
                Walk::WIDEST,
            );
            assert!(matches!(answer, Err(Refusal::Inactive(_))), "{what}");
            let ran = program_answers(&r.fresh, &bench, &*built, &input, 1_000_000);
            assert!(says(&ran, OUT_OF_DATE), "{what}: {ran:?}");
            refused += 1;
        }
    }
    println!("COUNT stale {refused}");
    assert_eq!(refused, 19, "swaps of a pool of another epoch");
}

/// **A way that wants a signature** is quoted by none and built by none.
#[test]
fn a_way_that_wants_a_signature() {
    let mut refused = 0;
    for r in cases() {
        let pool = r.open(&r.fresh);
        let pair = pool.pair();
        for input in [pair.base.mint, pair.quote.mint] {
            if r.ways().contains(&input) {
                continue;
            }
            let answer = quote(
                &r.fresh,
                &*pool,
                &input,
                1_000_000,
                Mode::ExactIn,
                Walk::WIDEST,
            );
            assert!(matches!(answer, Err(Refusal::Inactive(_))), "{}", r.name);
            let req = request(&r.fresh, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
            let leg = pool.leg(&req, &r.fresh.chain(), &r.fresh.clock());
            assert!(leg.is_err(), "{}", r.name);
            refused += 1;
        }
    }
    println!("COUNT signed {refused}");
    assert_eq!(refused, 3, "ways that want a signature");
}

/// **A withdrawal is paid from the reserve and no further**: what the
/// module says a reserve can pay is what the program lets out of it, to
/// the lamport, but on a pool someone sent lamports: there the module says
/// less.
#[test]
fn the_reserve_pays_what_the_module_says_and_no_more() {
    let mut held = 0;
    for r in cases() {
        let state = r.state();
        if state.withdraw_authority.is_some() || r.name == WITHHOLDS {
            continue;
        }
        // The program counts the reserve's own lamports but for its rent:
        // the module's count leaves what it was sent.
        let (real, most) = r.reserve();
        assert!(most <= real, "{}", r.name);
        println!("{}: {most} of {real}", r.name);
        let pool = r.open(&r.fresh);
        let input = pool.pair().base.mint;
        let ask = |amount| {
            quote(
                &r.fresh,
                &*pool,
                &input,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            )
        };
        // The largest amount the module quotes, by halving.
        let (mut low, mut high) = (1u64, state.supply);
        while low < high {
            let middle = low + (high - low).div_ceil(2);
            match ask(middle) {
                Err(Refusal::NoDepth) if middle > 2 => high = middle - 1,
                _ => low = middle,
            }
        }
        let paid = ask(low).unwrap().amount;
        assert!(paid <= most, "{}: {paid} of {most}", r.name);
        let ran = program_answers(&r.fresh, &r.fresh, &*pool, &input, low);
        assert_eq!(ran, Ok(()), "{}: {low}", r.name);
        // Past the reserve's own lamports the program refuses it too.
        let past = u128::from(low) * u128::from(real) / u128::from(most.max(1));
        let past = u64::try_from(past * 1_001 / 1_000 + 10).unwrap();
        if past <= state.supply {
            let ran = program_answers(&r.fresh, &r.fresh, &*pool, &input, past);
            assert!(says(&ran, TOO_LARGE), "{}: {past}: {ran:?}", r.name);
        }
        held += 1;
    }
    println!("COUNT reserves {held}");
    assert_eq!(held, 8, "reserves");
}

/// **The module registers beside the others**, and a pool's account is
/// told for what it is by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        DEPLOYS[0].1 as &'static dyn Venue,
        DEPLOYS[1].1,
        DEPLOYS[2].1,
        &dad_venue_saber::MODULE,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
    ])
    .unwrap();
    for r in cases() {
        let account = &r.case.accounts[&r.key()];
        let roles: Vec<(Address, Role)> = registry
            .roles(&account.owner, &account.data)
            .map(|(venue, role)| (venue.info().program, role))
            .collect();
        assert_eq!(roles, [(r.deploy.info.program, Role::Pool)], "{}", r.name);
        // Only a pool that wants a signature both ways says it is stopped.
        let trades = r.deploy.trading(Role::Pool, &account.data);
        assert_eq!(trades, Some(!r.ways().is_empty()), "{}", r.name);
    }
}

/// **The programs of the cases are the builds the module says it was
/// proved against**, and their images on chain are as long as the module
/// and `dad-tx` declare them.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let mut images = 0;
    for (prefix, deploy) in DEPLOYS {
        images += the_builds_and_the_images(deploy.info(), prefix);
    }
    println!("COUNT images {images}");
    assert_eq!(images, 55, "images held to the chain's");
}

/// One deploy's builds and images, held to its cases': how many images.
fn the_builds_and_the_images(info: &Info, prefix: &str) -> usize {
    let mut images = 0;
    let mut cases_ran = std::collections::BTreeSet::new();
    for (name, case, _) in recorded(prefix) {
        for (program, build) in &case.programs {
            assert!(build.deployed_slot <= case.slot, "{name}: {program}");
        }
        for program in std::iter::once(info.program).chain(info.also_loads.iter().map(|(p, _)| *p))
        {
            let ran = case
                .programs
                .get(&program)
                .unwrap_or_else(|| panic!("{name}: {program} is not in the case"));
            cases_ran.insert((program, ran.sha256, ran.deployed_slot));
            assert!(
                info.proved.iter().any(|build| build.program == program
                    && build.sha256 == ran.sha256
                    && build.deployed_slot == ran.deployed_slot),
                "{name}: {program} deployed at {} with SHA-256 {} is not in the module's `proved`",
                ran.deployed_slot,
                ran.sha256_hex()
            );
        }
        let declared = std::iter::once((info.program, info.image))
            .chain(info.also_loads.iter().copied())
            .chain(dad_tx::budget::IMAGES);
        for (program, image) in declared {
            let Some(recorded) = case.programs.get(&program) else {
                continue;
            };
            assert_eq!(image, recorded.image(), "{name}: the image of {program}");
            images += 1;
        }
    }
    for build in info.proved {
        assert!(
            cases_ran.contains(&(build.program, build.sha256, build.deployed_slot)),
            "{} deployed at {}: in the module's `proved`, and no case ran it",
            build.program,
            build.deployed_slot
        );
    }
    assert_eq!(
        (info.proved.len(), cases_ran.len()),
        (2, 2),
        "builds the module names, builds the cases ran"
    );
    images
}
