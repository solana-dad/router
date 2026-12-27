//! **The Perena Star module against its program** (`bankineco`, its own
//! name for itself).
//!
//! Each vault that has shares is opened by the module from the bench's
//! accounts: USD*, whose vault two tranches hold a part of, and three of
//! one asset each. The module quotes, builds, and the program runs what it
//! built. The instructions carry no minimum, so what reaches the trader is
//! compared with the quote at every size.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, names, quote, recorded, request, swap, unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Candidate, Decline, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_bankineco::accounts::{Tranches, Vault};
use dad_venue_bankineco::price::{Rate, Way};
use dad_venue_bankineco::{program, StarVault, MODULE};

const READ_NAMED: (usize, usize) = (16, 1280);
const RAN_REFUSED: (usize, usize) = (59, 13);
const TWO_WAYS: usize = 8;
const WRITTEN: (usize, usize) = (8, 0);
const IMAGES: usize = 16;

const CASES: &str = "bankineco-";

/// The slot of the build the chain ran before the cases' (`1a00869f…`).
/// Both answered the same transactions the same, to the atom.
const BUILD_BEFORE: u64 = 476_035_109;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a vault is asked for, each way: from an atom, through the
/// ones whose fee is no whole share, to more than any holds of its asset.
const LADDER: [u64; 9] = [
    1,
    2,
    1_000,
    2_500,
    1_000_000,
    12_345_678,
    1_000_000_000,
    20_000_000_000,
    50_000_000_000_000,
];

/// The pool of a case: the one account of it that is a pool.
fn pool_of(case: &Case) -> Address {
    let info = MODULE.info();
    let mut pools = case
        .accounts
        .iter()
        .filter(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
        .map(|(key, _)| *key);
    let pool = pools.next().expect("a case with no pool");
    assert_eq!(pools.next(), None, "a case with two pools");
    pool
}

/// The case's pool, opened from the bench as it is now.
fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input}");
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{what}: read");
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                let req = request(&bench, &*pool, &input, 1_000, 1, Mode::ExactIn);
                let leg = pool
                    .leg(&req, &bench.chain(), &bench.clock())
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                let keys = names(&leg);
                named += keys.len();
                assert_eq!(
                    unaccounted(&case, &bench, keys),
                    [],
                    "{what}: wallet {who}: named"
                );
            }
        }
    }
    println!("COUNT accounts read {read}, named {named}");
    assert_eq!((read, named), READ_NAMED, "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every vault: the destination receives the quote and the
/// source loses the amount. Where the module has no number, the program
/// refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    // The swaps that burnt more than a fifth under what their leg
    // declares, and those that burnt more than it: none.
    let mut short = Vec::new();
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        assert_eq!(
                            Some(quoted.fee_mint),
                            pair.other(&input).map(|s| s.mint),
                            "{what}"
                        );
                        let mut bench = fresh.clone();
                        let req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| {
                                panic!("{what}: quoted {}: {why}", quoted.amount)
                            });
                        holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        let received = ran.outcome.token_delta(&ran.leg.destination);
                        let paid = -ran.outcome.token_delta(&ran.leg.source);
                        assert_eq!(
                            (paid, received),
                            (i128::from(amount), i128::from(quoted.amount)),
                            "{what}: paid and received"
                        );
                        let units = ran.leg_units();
                        let declared = u64::from(ran.leg.compute_units);
                        if declared * 5 < units * 6 || declared < units {
                            short.push(format!("{what}: burnt {units} of the {declared} declared"));
                        }
                        least = least.min(units);
                        most = most.max(units);
                        println!("{what}: {} out, burnt {units} of {declared}", quoted.amount);
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let mut bench = fresh.clone();
                        let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                        let why = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .err();
                        assert!(
                            why.is_some(),
                            "{what}: the module has no price and the program ran it"
                        );
                        println!("{what}: refused by both: {}", why.unwrap());
                        refused += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!(
        "COUNT a swap burnt {least} to {most} compute units; ran {ran_all}, refused {refused}"
    );
    assert_eq!(
        short,
        Vec::<String>::new(),
        "swaps whose declaration is off"
    );
    assert_eq!(
        (ran_all, refused),
        RAN_REFUSED,
        "swaps to the atom, refused by both"
    );
}

/// **The program pays the wallet that signs**, both ways: a leg for
/// another wallet is declined, and the same swap with its destination
/// moved to that wallet's account is refused by the program.
#[test]
fn a_leg_for_another_wallet_is_refused_by_both() {
    let mut refused = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input} for another wallet");
            assert!(!MODULE.info().pays_another_wallet(&pair, &input), "{what}");
            let mut bench = fresh.clone();
            let amount = 1_000_000;
            let pays = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|why| panic!("{what}: {why}"))
                .amount;
            let mut req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
            check::descriptor(
                &MODULE,
                &*pool,
                &req,
                &ANOTHER,
                &fresh.chain(),
                &fresh.clock(),
            )
            .unwrap_or_else(|why| panic!("{what}: {why}"));
            let mut leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            req.recipient = ANOTHER;
            assert!(
                matches!(
                    pool.leg(&req, &fresh.chain(), &fresh.clock()),
                    Err(Decline::Recipient(_))
                ),
                "{what}"
            );
            let (gives, output) = (pair.side(&input).unwrap(), pair.other(&input).unwrap());
            let theirs =
                dad_token::pda::ata(&ANOTHER, &output.token_program, &output.mint).unwrap();
            for meta in &mut leg.swap.accounts {
                if meta.pubkey == leg.destination {
                    meta.pubkey = theirs;
                }
            }
            leg.destination = theirs;
            leg.token_accounts[1].address = theirs;
            leg.token_accounts[1].owner = ANOTHER;
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &gives.token_program, amount)
                .unwrap();
            assert!(bench.run(&leg).is_err(), "{what}: the program ran it");
            refused += 1;
        }
    }
    assert_eq!(refused, TWO_WAYS, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's. A swap creates nothing: the
/// leg declares no rent, and the trader has the lamports it had.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let amount = 1_000_000;
            let pays = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap()
                .amount;
            let what = format!("{name}: {amount} of {input}, another payer");
            let mut bench = fresh.clone();
            bench.payer = wallet(3);
            let trader = bench.trader;
            let lamports = bench.account(&trader).unwrap().lamports;
            let req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, pays))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                bench.account(&trader).unwrap().lamports,
                lamports,
                "{what}: the trader's lamports"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, TWO_WAYS, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program swaps, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut ran_all, mut no_price) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, built_for, written) in [
            (pair.quote.mint, 3_000_000u64, 1_333_333u64),
            (pair.base.mint, 2_900_000, 2_000_000),
        ] {
            let what = format!("{name}: {written} of {input} written over {built_for}");
            let (Ok(_), Ok(other)) = (
                quote(
                    &fresh,
                    &*pool,
                    &input,
                    built_for,
                    Mode::ExactIn,
                    Walk::WIDEST,
                ),
                quote(&fresh, &*pool, &input, written, Mode::ExactIn, Walk::WIDEST),
            ) else {
                no_price += 1;
                continue;
            };
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, built_for, 1, Mode::ExactIn);
            let ran = with_input(&mut bench, &*pool, &req, written)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (written, other.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(other.amount),
                "{what}: received against the quote of what was written"
            );
            assert_eq!(
                -ran.outcome.token_delta(&ran.leg.source),
                i128::from(written),
                "{what}: paid"
            );
            ran_all += 1;
        }
    }
    println!("COUNT written {ran_all}, no price {no_price}");
    assert_eq!(
        (ran_all, no_price),
        WRITTEN,
        "legs run with another input, without a price"
    );
}

/// `bench` with `bytes` written at `at` of the account `key`.
fn written(bench: &Bench, key: &Address, at: usize, bytes: &[u8]) -> Bench {
    let mut bench = bench.clone();
    let mut account = bench.account(key).unwrap();
    account.data[at..at + bytes.len()].copy_from_slice(bytes);
    bench.svm.set_account(*key, account).unwrap();
    bench
}

/// The program's answer to a swap of `amount` built on `fresh`, where it
/// trades, and run on `bench`.
fn program_answers(
    fresh: &Bench,
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
) -> Result<u64, String> {
    let mut bench = bench.clone();
    let req = request(fresh, pool, input, amount, 1, Mode::ExactIn);
    let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
    let side = pool.pair().side(input).unwrap();
    let trader = bench.trader;
    bench
        .fund(&trader, input, &side.token_program, amount)
        .unwrap();
    let ran = bench.run(&leg)?;
    Ok(u64::try_from(ran.token_delta(&leg.destination)).unwrap())
}

/// **What stops a vault stops both**, and an atom or a second short of it
/// stops neither: the circuit breaker, the age of the price, a price not
/// set, the vault's holding, what it lets out in its window, its most
/// value, a fee of the whole amount and one over it.
#[test]
fn a_vaults_state_and_limits_hold_to_the_atom() {
    let mut held = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let key = pool.key();
        let state = *StarVault::at(key, &fresh.chain()).unwrap().state();
        let (share, asset) = (pool.pair().base.mint, pool.pair().quote);
        let vault_asset = program::Kept::of(&key, &asset).unwrap().vault_asset;
        let now = fresh.clock().unix_timestamp;
        let amount = 1_000_000;
        let paid = |input: &Address| {
            quote(&fresh, &*pool, input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap()
                .amount
        };
        // What a withdrawal's window counts (its value less the fee, in the
        // program's dollars), and what a deposit brings.
        let tranches = program::Kept::of(&key, &asset).unwrap().tranches;
        let theirs = fresh.account(&tranches).map_or(0, |account| {
            let tranches = Tranches::decode(&account.data).unwrap();
            tranches.junior + tranches.senior
        });
        let [leaves, brings] = [
            (Way::Withdraw, state.burn_fee_bps),
            (Way::Deposit, state.mint_fee_bps),
        ]
        .map(|(way, fee)| {
            let worth = state.value - theirs;
            let rate = Rate::new(way, state.price, state.shares, worth, fee).unwrap();
            rate.filled(amount).unwrap().value
        });
        let base = Vault::HOLDINGS_AT;
        let word = |number: u64| number.to_le_bytes().to_vec();
        let window = |most: u64| [word(now as u64 - 5), word(60), word(1_000), word(most)].concat();
        let both = [share, asset.mint];
        // The account that is written, where and what; the ways asked, and
        // whether they still trade.
        type Written<'a> = (&'a str, Address, usize, Vec<u8>, &'a [Address], bool);
        let table: Vec<Written> = vec![
            ("halted", key, 12, vec![1], &both, false),
            (
                "a day old",
                key,
                base + 40,
                word(now as u64 - 86_400),
                &both,
                false,
            ),
            (
                "a second under a day",
                key,
                base + 40,
                word(now as u64 - 86_399),
                &both,
                true,
            ),
            ("no price", key, base + 32, word(0), &both, false),
            (
                "holding it",
                vault_asset,
                64,
                word(paid(&share)),
                &both[..1],
                true,
            ),
            (
                "holding an atom less",
                vault_asset,
                64,
                word(paid(&share) - 1),
                &both[..1],
                false,
            ),
            (
                "a window of it",
                key,
                1_616,
                window(1_000 + leaves),
                &both[..1],
                true,
            ),
            (
                "a window an atom short",
                key,
                1_616,
                window(999 + leaves),
                &both[..1],
                false,
            ),
            (
                "its most value",
                key,
                656,
                word(state.value + brings),
                &both[1..],
                true,
            ),
            (
                "its most value an atom short",
                key,
                656,
                word(state.value + brings - 1),
                &both[1..],
                false,
            ),
            (
                "a fee of the whole",
                key,
                96,
                [10_000u16.to_le_bytes(); 2].concat(),
                &both,
                false,
            ),
            (
                "a fee over it",
                key,
                96,
                [10_001u16.to_le_bytes(); 2].concat(),
                &both,
                false,
            ),
            (
                "a fee both ways",
                key,
                96,
                [30u16.to_le_bytes(); 2].concat(),
                &both,
                true,
            ),
        ];
        for (what, at, place, bytes, inputs, runs) in table {
            let bench = written(&fresh, &at, place, &bytes);
            let now_open = open(&bench, &case);
            for input in inputs {
                let answer = quote(
                    &bench,
                    &*now_open,
                    input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                );
                let ran = program_answers(&fresh, &bench, &*pool, input, amount);
                // A swap that pays nothing runs, and is not quoted.
                let pays = ran.as_ref().is_ok_and(|received| *received != 0);
                assert_eq!(
                    (answer.is_ok(), pays),
                    (runs, runs),
                    "{name}: {what}, {input} in: {answer:?}, {ran:?}"
                );
                if let (Ok(quoted), Ok(received)) = (answer, ran) {
                    assert_eq!(quoted.amount, received, "{name}: {what}, {input} in");
                }
                held += 1;
            }
        }
    }
    assert_eq!(held, 80, "swaps at a limit");
}

/// **The module registers beside the others**, and a pool's account is
/// told for what it is by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_perena::MODULE,
        &dad_venue_stableswap::MODULE,
        &dad_venue_saber::MODULE,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("bankineco-usd-star").remove(0);
    let key = pool_of(&case);
    let account = &case.accounts[&key];
    let roles: Vec<(Address, Role)> = registry
        .roles(&account.owner, &account.data)
        .map(|(venue, role)| (venue.info().program, role))
        .collect();
    assert_eq!(roles, [(program::PROGRAM, Role::Pool)]);
}

/// **The programs of the cases are the builds the module says it was
/// proved against**, and their images on chain are as long as the module
/// and `dad-tx` declare them.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    let mut images = 0;
    let mut cases_ran = std::collections::BTreeSet::new();
    for (name, case, _) in recorded(CASES) {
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
    println!("COUNT images {images}");
    assert_eq!(images, IMAGES, "images held to the chain's");
    for build in info.proved {
        if build.deployed_slot == BUILD_BEFORE {
            continue;
        }
        assert!(
            cases_ran.contains(&(build.program, build.sha256, build.deployed_slot)),
            "{} deployed at {}: in the module's `proved`, and no case ran it",
            build.program,
            build.deployed_slot
        );
    }
    assert_eq!(
        (info.proved.len(), cases_ran.len()),
        (2, 1),
        "builds the module names, builds the cases ran"
    );
}
