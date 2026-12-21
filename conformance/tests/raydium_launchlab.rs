//! **The Raydium LaunchLab module against the LaunchLab program.**
//!
//! Every recorded curve (quoted in wrapped SOL, in two tokens of the
//! token program and in two of Token-2022, one of which withholds a fee
//! on every transfer; a coin under either token program, with a fee of
//! its own or none; fees of the platform from none to 5% and of the
//! creator from none to 0.5%; and two curves that migrated) is opened by
//! the module from the bench's accounts. The module quotes, builds, and
//! the program runs what it built with a slippage of zero: a quote one
//! atom above what the program pays reverts, one atom below fails the
//! comparison.

use std::sync::Arc;

use dad_conformance::bench::{wallet, Without, WALLETS};
use dad_conformance::proof::{
    holds, is_an_error_of, is_the_venues, names, one_atom_short, quote, recorded, request, swap,
    swap_alone, to_create, trades_by_its_bytes, unaccounted, Ran,
};
use dad_conformance::spot::{is_the_rounding, refuses_more};
use dad_conformance::{Bench, Case};
use dad_token::address::{RENT_SYSVAR, TOKEN_2022_PROGRAM};
use dad_venue::{
    check, Address, Candidate, Decline, Leg, LegReq, Mode, Pool, Query, Refusal, Role,
    TokenAccount, Venue, Walk,
};
use dad_venue_raydium_launchlab::accounts::PoolState;
use dad_venue_raydium_launchlab::price::Rates;
use dad_venue_raydium_launchlab::trade::{self, Amounts};
use dad_venue_raydium_launchlab::{program, LaunchLabPool, MODULE};

const CASES: &str = "raydium-launchlab-";

/// The program's own errors, by their numbers and the names its log gives
/// them: an input it does not take (`InvalidInput`); an output under its
/// minimum or an input over its maximum (`ExceededSlippage`); a curve that
/// does not raise (`PoolMigrated`); and those of the framework it is
/// written in: an amount that must be above zero and is not
/// (`RequireGtViolated`), one that must reach another and does not
/// (`RequireGteViolated`), and an account the instruction names read-only
/// that the swap writes (`ConstraintMut`).
const INVALID_INPUT: u32 = 6_002;
const EXCEEDED_SLIPPAGE: u32 = 6_004;
const POOL_MIGRATED: u32 = 6_006;
const REQUIRE_GT: u32 = 2_505;
const REQUIRE_GTE: u32 = 2_506;
const NOT_MUTABLE: u32 = 2_000;

/// A wallet that is not the bench's trader: the last of the bench's own,
/// whose token accounts the cases account for as they do the trader's.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a curve is asked for, each way: from an atom to twenty
/// thousand SOL or twenty trillion atoms of a coin, past what any
/// recorded curve takes, and half of the most a balance can be.
const LADDER: [u64; 9] = [
    1,
    1_000,
    1_000_000,
    10_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
    20_000_000_000_000,
    u64::MAX / 2,
];

/// The curve of a case: the one account of it that is a curve.
fn pool_of(case: &Case) -> Address {
    let info = MODULE.info();
    let mut pools = case
        .accounts
        .iter()
        .filter(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
        .map(|(key, _)| *key);
    let pool = pools.next().expect("a case with no curve");
    assert_eq!(pools.next(), None, "a case with two curves");
    pool
}

/// The case's curve, opened from the bench as it is now.
fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The case's curve as the module's own type.
fn typed(bench: &Bench, case: &Case) -> LaunchLabPool {
    let key = pool_of(case);
    LaunchLabPool::at(key, &bench.chain()).unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

fn state(bench: &Bench, key: &Address) -> PoolState {
    PoolState::decode(&bench.account(key).unwrap().data).unwrap()
}

/// The balance of a token account of the bench.
fn balance(bench: &Bench, key: &Address) -> u64 {
    dad_token::account::balance(&bench.chain(), key).unwrap()
}

/// The balance of a fee vault, nothing where the vault is not there yet:
/// no account, or lamports at its address and no token account.
fn held_in(bench: &Bench, key: &Address) -> u64 {
    match bench.account(key) {
        Some(account) if dad_token::account::decode(&account.data, &account.owner).is_some() => {
            balance(bench, key)
        }
        _ => 0,
    }
}

fn query<'a>(
    chain: &'a dad_conformance::Chain<'a>,
    clock: &'a dad_venue::Clock,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Query<'a> {
    Query {
        accounts: chain,
        clock,
        input: *input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

/// What a transfer of `amount` of the curve's quote withholds, at the
/// bench's epoch: nothing for a mint that withholds nothing.
fn withheld(bench: &Bench, own: &LaunchLabPool, amount: u64) -> u64 {
    let quote = own.pair().quote;
    dad_token::mint::transfer_fee(&bench.chain(), &quote.mint, &quote.token_program)
        .unwrap()
        .map_or(0, |fee| fee.fee(amount, bench.clock().epoch).unwrap())
}

/// `true` for a case whose curve trades.
fn trades(bench: &Bench, case: &Case) -> bool {
    typed(bench, case).state().status == 0
}

/// **The states a proof runs on**: each curve that trades as recorded, and
/// after a pinned buy of a third of what it has left, so that every curve
/// has coins to buy back, whatever it sold when it was recorded.
fn states() -> Vec<(String, Case, Bench)> {
    let mut out = Vec::new();
    for (name, case, fresh) in recorded(CASES) {
        if !trades(&fresh, &case) {
            continue;
        }
        let own = typed(&fresh, &case);
        let pool = open(&fresh, &case);
        let input = own.pair().quote.mint;
        let third = own.curve().left().unwrap() / 3;
        let bought = quote(&fresh, &*pool, &input, third, Mode::ExactOut, Walk::WIDEST)
            .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
        let mut after = fresh.clone();
        let req = request(&after, &*pool, &input, bought.amount, third, Mode::ExactOut);
        swap(&mut after, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{name}: {decline}"))
            .ran()
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        out.push((format!("{name} as recorded"), case.clone(), fresh));
        out.push((format!("{name} bought"), case, after));
    }
    out
}

/// What a swap did, as a proof holds it.
struct Done {
    received: u64,
    paid: u64,
    units: u64,
    declared: u32,
}

/// **A swap at zero slippage, held to the module's quote**: with the
/// input pinned the destination receives the quote to the atom and the
/// source loses the amount; with the output pinned the destination
/// receives the amount and the source loses the quote. The limit the leg
/// wrote is the request's; the fee the quote states is the one the
/// program charged, by the curve's counter of the protocol's share, by
/// the two fee vaults and by the quote vault; the curve the swap leaves
/// is the one the module said it would leave, and opens again as itself;
/// the leg declares no less compute than its instruction burnt; and
/// everything a swap is held to holds.
fn held(
    name: &str,
    case: &Case,
    bench: &mut Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Done {
    let pool = open(bench, case);
    let own = typed(bench, case);
    let key = pool.key();
    let pair = pool.pair();
    let what = format!("{name}: {amount} of {input}, {mode:?}");
    let quoted = quote(bench, &*pool, input, amount, mode, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    let (also, left) = own
        .after(&query(&bench.chain(), &bench.clock(), input, amount, mode))
        .unwrap_or_else(|refusal| panic!("{what}: the curve after: {refusal}"));
    assert_eq!(also, quoted, "{what}: the quote beside the curve it leaves");
    let req = request(bench, &*pool, input, amount_in, amount_out, mode);
    one_atom_short(bench, &*pool, &req, EXCEEDED_SLIPPAGE)
        .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
    let before = state(bench, &key);
    let vaults = (
        held_in(bench, &own.platform_fee_vault()),
        held_in(bench, &own.creator_fee_vault()),
        balance(bench, &before.quote_vault),
    );
    // The lamports at a vault's address that holds no vault yet.
    let lamports_of = |vault: &Address| match bench.account(vault) {
        Some(account) if account.data.is_empty() => Some(account.lamports),
        _ => None,
    };
    let lamports_at = (
        lamports_of(&own.platform_fee_vault()),
        lamports_of(&own.creator_fee_vault()),
    );
    // Beside the creation of each token account it needs; and alone,
    // where they are all there already, as a caller that holds them
    // sends it.
    let ran = if to_create(
        bench,
        &pool.leg(&req, &bench.chain(), &bench.clock()).unwrap(),
    ) == 0
    {
        swap_alone(bench, &*pool, &req)
    } else {
        swap(bench, &*pool, &req)
    }
    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
    .ran()
    .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
    holds(bench, case, &*pool, &req, &ran, (amount_in, amount_out))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let received = ran.outcome.token_delta(&ran.leg.destination);
    let paid = -ran.outcome.token_delta(&ran.leg.source);
    assert_eq!(
        (paid, received),
        (i128::from(amount_in), i128::from(amount_out)),
        "{what}: paid and received"
    );
    assert_eq!(
        ran.leg.amount_in_at.is_some(),
        mode == Mode::ExactIn,
        "{what}"
    );
    // The fee, in the quote, shared out as the module says: the
    // protocol's counted on the curve, the platform's and the creator's
    // paid into their vaults, less what the quote withholds on that
    // transfer; and the quote vault moves by what the curve raised and
    // the protocol's share, the two others having left it.
    assert_eq!(quoted.fee_mint, pair.quote.mint, "{what}");
    let rates = own.rates(&bench.chain()).unwrap();
    let shares = rates.split(quoted.fee_amount).unwrap();
    let after = state(bench, &key);
    assert_eq!(
        after.quote_protocol_fee - before.quote_protocol_fee,
        shares.protocol,
        "{what}: the protocol's share"
    );
    let paid_into = |share: u64| share - withheld(bench, &own, share);
    // A vault of wrapped SOL the swap creates over lamports its address
    // held already wraps what they had past its rent.
    let wrapped_before = |before: &Option<u64>, vault: &Address| -> u64 {
        match before {
            Some(lamports) if pair.quote.mint == dad_token::address::WRAPPED_SOL_MINT => {
                let len = bench.account(vault).unwrap().data.len();
                lamports.saturating_sub(vault_rent(bench, len))
            }
            _ => 0,
        }
    };
    assert_eq!(
        (
            balance(bench, &own.platform_fee_vault())
                - vaults.0
                - wrapped_before(&lamports_at.0, &own.platform_fee_vault()),
            balance(bench, &own.creator_fee_vault())
                - vaults.1
                - wrapped_before(&lamports_at.1, &own.creator_fee_vault())
        ),
        (paid_into(shares.platform), paid_into(shares.creator)),
        "{what}: the platform's and the creator's shares"
    );
    let raised = i128::from(after.real_quote) - i128::from(before.real_quote);
    assert_eq!(
        i128::from(balance(bench, &after.quote_vault)) - i128::from(vaults.2),
        raised + i128::from(shares.protocol),
        "{what}: the quote vault"
    );
    // The fee is what lies between what the trader gave or received and
    // what the curve raised or paid out, but for what the quote withholds.
    let fee = i128::from(quoted.fee_amount);
    let lost = |amount: u64| i128::from(withheld(bench, &own, amount));
    if *input == pair.quote.mint {
        assert_eq!(
            i128::from(amount_in) - lost(amount_in) - fee,
            raised,
            "{what}: the fee between what was given and what the curve raised"
        );
    } else {
        let gross = (-raised) as u64;
        assert_eq!(
            -raised - fee - lost(gross - quoted.fee_amount),
            i128::from(amount_out),
            "{what}: the fee between what the curve paid out and what was received"
        );
    }
    // The curve the swap leaves.
    assert_eq!(*left.state(), after, "{what}: the curve the swap leaves");
    assert_eq!(left, typed(bench, case), "{what}: the curve opened again");
    let again = pool
        .reopen(&bench.chain())
        .expect("a curve answers for itself")
        .unwrap_or_else(|refusal| panic!("{what}: the curve asked again: {refusal}"));
    if after.status == 0 {
        for probe in [1_000_000, 3_000_000_000] {
            for mint in [pair.quote.mint, pair.base.mint] {
                assert_eq!(
                    quote(bench, &*again, &mint, probe, Mode::ExactIn, Walk::WIDEST),
                    left.quote(&query(
                        &bench.chain(),
                        &bench.clock(),
                        &mint,
                        probe,
                        Mode::ExactIn
                    )),
                    "{what}: {probe} of {mint} on the curve asked again"
                );
            }
        }
    }
    // What the leg declares covers what its instruction burnt.
    let units = ran.leg_units();
    assert!(
        units <= u64::from(ran.leg.compute_units),
        "{what}: burnt {units}, declared {}",
        ran.leg.compute_units
    );
    Done {
        received: received as u64,
        paid: paid as u64,
        units,
        declared: ran.leg.compute_units,
    }
}

/// **The swap the module has no number for, sent anyway for one atom
/// out**, and the program's answer: `Err` with its words where it
/// refuses.
fn sent_anyway(
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
) -> Result<Ran, String> {
    let mut bench = bench.clone();
    let req = request(&bench, pool, input, amount, 1, Mode::ExactIn);
    swap(&mut bench, pool, &req)
        .unwrap_or_else(|decline| panic!("{input} {amount}: no leg: {decline}"))
        .ran()
}

/// The address of a curve, from its two mints.
fn pool_key(s: &PoolState) -> Address {
    program::pool(&s.base_mint, &s.quote_mint).unwrap()
}

/// **A swap built by hand from the module's own instruction**, for the
/// trader of `bench`, with amounts the module's leg does not write: the
/// curve's own accounts and the wallet's two token accounts, and the
/// trader is given what it may pay.
fn by_hand(bench: &mut Bench, own: &LaunchLabPool, buy: bool, amounts: Amounts) -> Leg {
    let pair = own.pair();
    let s = own.state();
    let trader = bench.trader;
    let ata = |side: &dad_venue::Side| {
        dad_token::pda::ata(&trader, &side.token_program, &side.mint).unwrap()
    };
    let swap = trade::swap(
        &trade::Accounts {
            trader,
            global_config: s.global_config,
            platform_config: s.platform_config,
            pool: pool_key(s),
            base_token_account: ata(&pair.base),
            quote_token_account: ata(&pair.quote),
            base_vault: s.base_vault,
            quote_vault: s.quote_vault,
            base_mint: pair.base.mint,
            quote_mint: pair.quote.mint,
            base_token_program: pair.base.token_program,
            quote_token_program: pair.quote.token_program,
            platform_fee_vault: own.platform_fee_vault(),
            creator_fee_vault: own.creator_fee_vault(),
        },
        buy,
        amounts,
    );
    let (gives, receives) = if buy {
        (pair.quote, pair.base)
    } else {
        (pair.base, pair.quote)
    };
    let funds = match amounts {
        Amounts::ExactIn { amount_in, .. } => amount_in,
        Amounts::ExactOut { max_in, .. } => max_in,
    };
    bench
        .fund(&trader, &gives.mint, &gives.token_program, funds)
        .unwrap();
    let needs = |side: dad_venue::Side| TokenAccount {
        address: ata(&side),
        owner: trader,
        mint: side.mint,
        token_program: side.token_program,
    };
    Leg {
        swap,
        amount_in_at: None,
        amount_in_mask: None,
        source: ata(&gives),
        destination: ata(&receives),
        input_token_program: gives.token_program,
        output_token_program: receives.token_program,
        before: Vec::new(),
        token_accounts: vec![needs(gives), needs(receives)],
        payer_rent: 0,
        rent_ahead: 0,
        compute_units: 1_400_000,
    }
}

/// The first amount of the ladder the curve prices for `input`, from a
/// million atoms up, and what it pays.
fn priced(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<(u64, u64)> {
    LADDER.into_iter().skip(2).find_map(|amount| {
        quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST)
            .ok()
            .map(|quoted| (amount, quoted.amount))
    })
}

/// Writes `bytes` into an account of the bench at `at`.
fn write(bench: &mut Bench, key: &Address, at: usize, bytes: &[u8]) {
    let mut account = bench.account(key).unwrap();
    account.data[at..at + bytes.len()].copy_from_slice(bytes);
    bench.svm.set_account(*key, account).unwrap();
}

/// Takes an account off the bench's chain.
fn remove(bench: &mut Bench, key: &Address) {
    bench
        .svm
        .set_account(
            *key,
            solana_account::Account {
                lamports: 0,
                data: Vec::new(),
                owner: Address::default(),
                executable: false,
                rent_epoch: 0,
            },
        )
        .unwrap();
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets and in each mode, was recorded or was asked for at
/// the slot and found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named, mut complete) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input}");
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{what}: read");
            if !trades(&fresh, &case) {
                complete += 1;
                continue;
            }
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let req = request(&bench, &*pool, &input, 1_000_000, 1, mode);
                    let leg = pool
                        .leg(&req, &bench.chain(), &bench.clock())
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    let keys = names(&leg);
                    named += keys.len();
                    assert_eq!(
                        unaccounted(&case, &bench, keys),
                        [],
                        "{what}: wallet {who}, {mode:?}: named"
                    );
                }
            }
        }
    }
    assert_eq!(
        (read, named, complete),
        (124, 7200, 4),
        "accounts read, accounts named, ways of a curve that does not trade"
    );
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every curve that trades, as recorded and after a buy;
/// and where the module has no number, the program refuses the swap: an
/// input that pays nothing with its error for an amount that must be
/// above zero, and a sale of more than the curve sold with its own
/// refusal. A buy of more than the curve has left is the one the program
/// fills in part: a proof of its own holds it.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut too_small, mut too_large, mut in_part, mut described) = (0, 0, 0, 0, 0);
    let (mut least, mut most, mut closest) = (u64::MAX, 0, u64::MAX);
    for (name, case, fresh) in states() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            for amount in LADDER {
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(_) => {
                        let mut bench = fresh.clone();
                        let done = held(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
                        least = least.min(done.units);
                        most = most.max(done.units);
                        closest = closest.min(u64::from(done.declared) - done.units);
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        // Why, on numbers: what arrives buys more than the
                        // curve has left, or more than it sold is sold, or
                        // nothing comes out.
                        let rates = own.rates(&fresh.chain()).unwrap();
                        let curve = own.curve();
                        let past = if buy {
                            curve
                                .buy_exact_out(&rates, curve.left().unwrap())
                                .is_some_and(|last| amount > last.taken)
                        } else {
                            amount > curve.real_base
                        };
                        let answer = sent_anyway(&fresh, &*pool, &input, amount);
                        match (past, buy, answer) {
                            (true, true, Ok(_)) => in_part += 1,
                            (true, false, Err(why)) => {
                                assert!(
                                    why.contains("Panicked")
                                        || is_the_venues(&why, &program::PROGRAM, INVALID_INPUT),
                                    "{name}: {amount} of {input}: {why}"
                                );
                                too_large += 1;
                            }
                            (false, _, Err(why)) => {
                                assert!(
                                    is_the_venues(&why, &program::PROGRAM, REQUIRE_GT),
                                    "{name}: {amount} of {input}: {why}"
                                );
                                too_small += 1;
                            }
                            (past, buy, answer) => panic!(
                                "{name}: {amount} of {input}: past {past}, buy {buy}: {:?}",
                                answer.map(|ran| ran.outcome.compute_units)
                            ),
                        }
                    }
                    Err(other) => panic!("{name}: {amount} of {input}: {other}"),
                }
            }
        }
        // What the descriptor says of the venue holds on a swap of each
        // side that the curve prices.
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, quoted)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let req = request(&fresh, &*pool, &input, amount, quoted, Mode::ExactIn);
            check::descriptor(
                &MODULE,
                &*pool,
                &req,
                &ANOTHER,
                &fresh.chain(),
                &fresh.clock(),
            )
            .unwrap_or_else(|why| panic!("{name}: {input}: {why}"));
            described += 1;
        }
    }
    println!(
        "a swap burnt {least} to {most} compute units, {closest} under its leg at the closest"
    );
    assert_eq!(
        (ran_all, too_small, too_large, in_part, described),
        (166, 48, 52, 58, 33),
        "swaps to the atom, refused by both for paying nothing, for a sale past the curve, buys \
         filled in part, ways held to the descriptor"
    );
}

/// **A swap that pins its output takes what the module quoted, to the
/// atom**, each way, from an atom to half of what the curve still sells
/// or has raised. Where the module has no number, a sale is refused by the
/// program at any input; a buy of more than the curve has left has no
/// leg, and a proof of its own holds what the program does with it.
#[test]
fn a_pinned_swap_takes_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut declined) = (0, 0, 0);
    for (name, case, fresh) in states() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        let curve = own.curve();
        for (input, most) in [
            (pair.quote.mint, curve.left().unwrap()),
            (pair.base.mint, curve.real_quote),
        ] {
            for want in [
                1,
                most / 1_000_000,
                most / 1_000,
                most / 7,
                most / 2,
                most + 1,
            ] {
                if want == 0 {
                    continue;
                }
                match quote(&fresh, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST) {
                    Ok(_) => {
                        let mut bench = fresh.clone();
                        let done = held(&name, &case, &mut bench, &input, want, Mode::ExactOut);
                        assert_eq!(done.received, want, "{name}");
                        assert!(done.paid > 0, "{name}");
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) if input == pair.quote.mint => {
                        let req =
                            request(&fresh, &*pool, &input, u64::MAX / 4, want, Mode::ExactOut);
                        assert!(
                            matches!(
                                pool.leg(&req, &fresh.chain(), &fresh.clock()),
                                Err(Decline::Layout(_))
                            ),
                            "{name}: a pinned buy of {want} the module does not price has a leg"
                        );
                        declined += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        // The program refuses the same output at any input.
                        let mut bench = fresh.clone();
                        let req =
                            request(&bench, &*pool, &input, u64::MAX / 4, want, Mode::ExactOut);
                        let why = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{name}: {decline}"))
                            .outcome
                            .err()
                            .unwrap_or_else(|| {
                                panic!("{name}: the program paid {want} the module refuses")
                            });
                        assert!(sale_past_the_curve(&why), "{name}: {why}");
                        refused += 1;
                    }
                    Err(other) => panic!("{name}: {want} out for {input}: {other}"),
                }
            }
        }
    }
    assert_eq!(
        (ran_all, refused, declined),
        (163, 27, 18),
        "pinned swaps, sales refused by both, buys with no leg"
    );
}

/// **The program's refusal of a pinned sale past the curve**: of an
/// output past what it raised (`RequireGteViolated`), or of what that
/// output takes past what it sold (`InvalidInput`), whichever it meets
/// first.
fn sale_past_the_curve(why: &str) -> bool {
    is_the_venues(why, &program::PROGRAM, REQUIRE_GTE)
        || is_the_venues(why, &program::PROGRAM, INVALID_INPUT)
}

/// The largest input of `input` the module prices with its input pinned,
/// at most `high`, found by asking it: priced at the answer and at no
/// amount above it up to `high`, the prices in between being one stretch.
fn largest(bench: &Bench, pool: &dyn Pool, input: &Address, high: u64) -> Option<u64> {
    let priced =
        |amount: u64| quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST).is_ok();
    if priced(high) {
        return Some(high);
    }
    let mut low = high / 2;
    while low > 0 && !priced(low) {
        low /= 2;
    }
    if low == 0 {
        return None;
    }
    // `low` is priced, `high` is not.
    let mut high = high;
    while high - low > 1 {
        let mid = low + (high - low) / 2;
        if priced(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }
    Some(low)
}

/// **The largest swap each way is the module's, to the atom.** With the
/// input pinned, the largest buy the module prices and the sale of all the
/// curve sold are run and pay the quote; one atom more of the buy is one
/// the program fills in part, and one atom more of the sale is refused.
/// With the output pinned, the largest sale the module prices runs, and
/// one atom more is refused with the program's error for an amount that
/// does not reach another; the largest pinned buy takes what the curve has
/// left, less what the coin withholds, and completes the curve.
#[test]
fn the_largest_swap_each_way_is_the_modules_to_the_atom() {
    let (mut buys, mut sales, mut pinned, mut completed) = (0, 0, 0, 0);
    for (name, case, fresh) in states() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        let curve = own.curve();
        let rates = own.rates(&fresh.chain()).unwrap();
        // The buy: the last that the curve takes whole is below what
        // all it has left costs.
        let all = curve
            .buy_exact_out(&rates, curve.left().unwrap())
            .unwrap()
            .taken;
        let quote_side = pair.quote;
        let ceiling = dad_token::mint::transfer_fee(
            &fresh.chain(),
            &quote_side.mint,
            &quote_side.token_program,
        )
        .unwrap()
        .map_or(all, |fee| {
            fee.pre_fee_amount_at(all, Some(fresh.clock().epoch))
                .unwrap()
        });
        // Inputs a little past what all that is left costs still buy just
        // what is left, the output rounded down, and are taken whole: the
        // search goes past them.
        let last = largest(&fresh, &*pool, &quote_side.mint, ceiling.saturating_mul(2))
            .unwrap_or_else(|| panic!("{name}: no buy"));
        let mut bench = fresh.clone();
        held(
            &name,
            &case,
            &mut bench,
            &quote_side.mint,
            last,
            Mode::ExactIn,
        );
        // An atom more buys more than the curve has left: the program
        // takes less than it is given, all that is left costs, and pays all
        // that is left.
        let more = sent_anyway(&fresh, &*pool, &quote_side.mint, last + 1)
            .unwrap_or_else(|why| panic!("{name}: an atom more: {why}"));
        assert_eq!(
            (
                -more.outcome.token_delta(&more.leg.source),
                more.outcome.token_delta(&more.leg.destination)
            ),
            (
                i128::from(sent_for(&fresh, &quote_side, all)),
                i128::from(arrives(&fresh, &pair.base, curve.left().unwrap()))
            ),
            "{name}: an atom more than the largest buy"
        );
        assert!(
            sent_for(&fresh, &quote_side, all) <= last,
            "{name}: the fill in part takes no more than the largest buy"
        );
        buys += 1;
        // The sale of all the curve sold, more what the coin withholds on
        // its way in, and an atom more.
        if curve.real_base > 0 {
            let coin = pair.base;
            let ceiling =
                dad_token::mint::transfer_fee(&fresh.chain(), &coin.mint, &coin.token_program)
                    .unwrap()
                    .map_or(curve.real_base, |fee| {
                        fee.pre_fee_amount_at(curve.real_base, Some(fresh.clock().epoch))
                            .unwrap()
                            .saturating_add(1)
                    });
            if let Some(all) = largest(&fresh, &*pool, &coin.mint, ceiling) {
                let mut bench = fresh.clone();
                held(&name, &case, &mut bench, &coin.mint, all, Mode::ExactIn);
                let why = sent_anyway(&fresh, &*pool, &coin.mint, all + 1)
                    .err()
                    .unwrap_or_else(|| panic!("{name}: the program bought back more than it sold"));
                assert!(why.contains("Panicked"), "{name}: {why}");
                sales += 1;
            }
        }
        // The largest pinned sale: what the curve raised less the fee.
        let mut want = curve.real_quote;
        while want > 0
            && quote(
                &fresh,
                &*pool,
                &pair.base.mint,
                want,
                Mode::ExactOut,
                Walk::WIDEST,
            )
            .is_err()
        {
            want -= (want / 1_000_000).max(1);
        }
        let mut found = want;
        while quote(
            &fresh,
            &*pool,
            &pair.base.mint,
            found + 1,
            Mode::ExactOut,
            Walk::WIDEST,
        )
        .is_ok()
        {
            found += 1;
        }
        if found > 0 {
            let mut bench = fresh.clone();
            held(
                &name,
                &case,
                &mut bench,
                &pair.base.mint,
                found,
                Mode::ExactOut,
            );
            let mut bench = fresh.clone();
            let req = request(
                &bench,
                &*pool,
                &pair.base.mint,
                u64::MAX / 4,
                found + 1,
                Mode::ExactOut,
            );
            let why = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{name}: {decline}"))
                .outcome
                .err()
                .unwrap_or_else(|| panic!("{name}: the program paid an atom past the module"));
            assert!(sale_past_the_curve(&why), "{name}: {why}");
            pinned += 1;
        }
        // The largest pinned buy completes the curve where the coin
        // withholds nothing of what it has left.
        let coin = pair.base;
        let left = curve.left().unwrap();
        let mut want =
            dad_token::mint::transfer_fee(&fresh.chain(), &coin.mint, &coin.token_program)
                .unwrap()
                .map_or(left, |fee| {
                    fee.after_fee_at(left, Some(fresh.clock().epoch)).unwrap()
                });
        while quote(
            &fresh,
            &*pool,
            &quote_side.mint,
            want,
            Mode::ExactOut,
            Walk::WIDEST,
        )
        .is_err()
        {
            want -= 1;
        }
        assert!(
            quote(
                &fresh,
                &*pool,
                &quote_side.mint,
                want + 1,
                Mode::ExactOut,
                Walk::WIDEST
            )
            .is_err(),
            "{name}"
        );
        let mut bench = fresh.clone();
        held(
            &name,
            &case,
            &mut bench,
            &quote_side.mint,
            want,
            Mode::ExactOut,
        );
        if state(&bench, &pool.key()).status == 1 {
            let done = open(&bench, &case);
            trades_by_its_bytes(&MODULE, &bench, &*done, false, &name)
                .unwrap_or_else(|why| panic!("{why}"));
            completed += 1;
        }
    }
    assert_eq!(
        (buys, sales, pinned, completed),
        (18, 15, 15, 18),
        "largest buys, sales of all sold, largest pinned sales, curves a pinned buy completed"
    );
}

/// What `mint` withholds of `amount` on a transfer at the bench's epoch,
/// both ways: what arrives of what is sent, and what must be sent for it
/// to arrive.
fn arrives(bench: &Bench, side: &dad_venue::Side, amount: u64) -> u64 {
    dad_token::mint::transfer_fee(&bench.chain(), &side.mint, &side.token_program)
        .unwrap()
        .map_or(amount, |fee| {
            fee.after_fee_at(amount, Some(bench.clock().epoch)).unwrap()
        })
}

fn sent_for(bench: &Bench, side: &dad_venue::Side, amount: u64) -> u64 {
    dad_token::mint::transfer_fee(&bench.chain(), &side.mint, &side.token_program)
        .unwrap()
        .map_or(amount, |fee| {
            fee.pre_fee_amount_at(amount, Some(bench.clock().epoch))
                .unwrap()
        })
}

/// **A buy of more than the curve has left is one the program fills in
/// part, and it completes the curve.** With its input pinned the program
/// takes what all the curve has left costs, the module's own pinned price
/// of it to the atom, pays all of it, and leaves the rest of the input
/// with the trader; with its output pinned, built by hand, it pays what is
/// left, less than was pinned, for the same. The ordinary quote refuses
/// both, because neither fills its pinned amount. The budget quote prices
/// the first, and the module has no leg for the second. The curve left is
/// complete, as the module reads it, and every swap after it is refused by
/// both, each way and in each mode (`PoolMigrated`).
#[test]
fn a_buy_past_what_is_left_is_filled_in_part_and_completes_the_curve() {
    let (mut filled, mut pinned, mut after_it) = (0, 0, 0);
    for (name, case, fresh) in states() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        let curve = own.curve();
        let rates = own.rates(&fresh.chain()).unwrap();
        let left = curve.left().unwrap();
        let all = curve.buy_exact_out(&rates, left).unwrap();
        let costs = sent_for(&fresh, &pair.quote, all.taken);
        let gets = arrives(&fresh, &pair.base, left);
        for (mode, amount) in [(Mode::ExactIn, costs * 2), (Mode::ExactOut, left + 1)] {
            let what = format!("{name}: {amount}, {mode:?}, past what is left");
            assert_eq!(
                quote(&fresh, &*pool, &pair.quote.mint, amount, mode, Walk::WIDEST),
                Err(Refusal::NoDepth),
                "{what}"
            );
            let budget_quote = (mode == Mode::ExactIn).then(|| {
                own.quote_with_budget(&Query {
                    accounts: &fresh.chain(),
                    clock: &fresh.clock(),
                    input: pair.quote.mint,
                    amount,
                    mode,
                    walk: Walk::WIDEST,
                })
                .unwrap_or_else(|why| panic!("{what}: {why}"))
            });
            let mut bench = fresh.clone();
            let leg = match mode {
                Mode::ExactIn => {
                    let req = request(&bench, &*pool, &pair.quote.mint, amount, 1, mode);
                    pool.leg(&req, &bench.chain(), &bench.clock()).unwrap()
                }
                Mode::ExactOut => {
                    let req = request(&bench, &*pool, &pair.quote.mint, costs * 2, amount, mode);
                    assert!(
                        matches!(
                            pool.leg(&req, &bench.chain(), &bench.clock()),
                            Err(Decline::Layout(_))
                        ),
                        "{what}: a leg"
                    );
                    by_hand(
                        &mut bench,
                        &own,
                        true,
                        Amounts::ExactOut {
                            amount_out: amount,
                            max_in: costs * 2,
                        },
                    )
                }
            };
            let trader = bench.trader;
            bench
                .fund(
                    &trader,
                    &pair.quote.mint,
                    &pair.quote.token_program,
                    costs * 2,
                )
                .unwrap();
            let ran = bench
                .run(&leg)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                (
                    -ran.token_delta(&leg.source),
                    ran.token_delta(&leg.destination)
                ),
                (i128::from(costs), i128::from(gets)),
                "{what}: paid and received"
            );
            if let Some((paid, quote)) = budget_quote {
                assert_eq!(i128::from(paid), -ran.token_delta(&leg.source), "{what}");
                assert_eq!(
                    i128::from(quote.amount),
                    ran.token_delta(&leg.destination),
                    "{what}"
                );
                assert_eq!(quote.fee_amount, all.fee, "{what}");
            }
            let after = state(&bench, &pool.key());
            assert_eq!(
                (after.status, after.real_base),
                (1, curve.total_base_sell),
                "{what}"
            );
            // The leg declares what the fill in part burns.
            if mode == Mode::ExactIn {
                assert!(
                    ran.units_of_last(1) <= u64::from(leg.compute_units),
                    "{what}: burnt {}, declared {}",
                    ran.units_of_last(1),
                    leg.compute_units
                );
                filled += 1;
            } else {
                pinned += 1;
            }
            // Every swap after it, and its bytes say so.
            let done = open(&bench, &case);
            trades_by_its_bytes(&MODULE, &bench, &*done, false, &what)
                .unwrap_or_else(|why| panic!("{why}"));
            let done_typed = typed(&bench, &case);
            for (input, buy) in [(pair.quote.mint, true), (pair.base.mint, false)] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    assert!(
                        matches!(
                            quote(&bench, &*done, &input, 1_000_000, mode, Walk::WIDEST),
                            Err(Refusal::Inactive(_))
                        ),
                        "{what}: after it"
                    );
                    let req = request(&bench, &*done, &input, 1_000_000, 1, mode);
                    assert!(
                        matches!(
                            done.leg(&req, &bench.chain(), &bench.clock()),
                            Err(Decline::Layout(_))
                        ),
                        "{what}: a leg after it"
                    );
                    let mut later = bench.clone();
                    let amounts = match mode {
                        Mode::ExactIn => Amounts::ExactIn {
                            amount_in: 1_000_000,
                            min_out: 0,
                        },
                        Mode::ExactOut => Amounts::ExactOut {
                            amount_out: 1_000,
                            max_in: 1_000_000_000,
                        },
                    };
                    let leg = by_hand(&mut later, &done_typed, buy, amounts);
                    let why = later.run(&leg).err().unwrap_or_else(|| {
                        panic!("{what}: the program ran a swap on a complete curve")
                    });
                    assert!(
                        is_the_venues(&why, &program::PROGRAM, POOL_MIGRATED),
                        "{what}: {why}"
                    );
                    after_it += 1;
                }
            }
        }
    }
    assert_eq!(
        (filled, pinned, after_it),
        (18, 18, 144),
        "buys filled in part with the input pinned, with the output pinned, swaps refused after"
    );
}

/// **A curve that migrated has no quote and no leg, and the program
/// refuses its swaps**, each way and in each mode (`PoolMigrated`).
#[test]
fn a_migrated_curve_has_no_quote_and_the_program_refuses_its_swaps() {
    let mut refused = 0;
    for (name, case, fresh) in recorded(CASES) {
        let own = typed(&fresh, &case);
        if own.state().status != 2 {
            continue;
        }
        let pool = open(&fresh, &case);
        trades_by_its_bytes(&MODULE, &fresh, &*pool, false, &name)
            .unwrap_or_else(|why| panic!("{why}"));
        let pair = pool.pair();
        for (input, buy) in [(pair.quote.mint, true), (pair.base.mint, false)] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let what = format!("{name}: {input}, {mode:?}");
                assert_eq!(
                    quote(&fresh, &*pool, &input, 1_000_000, mode, Walk::WIDEST),
                    Err(Refusal::Inactive("the curve migrated")),
                    "{what}"
                );
                let req = request(&fresh, &*pool, &input, 1_000_000, 1, mode);
                assert_eq!(
                    pool.leg(&req, &fresh.chain(), &fresh.clock()),
                    Err(Decline::Layout("the curve migrated")),
                    "{what}"
                );
                let mut bench = fresh.clone();
                let amounts = match mode {
                    Mode::ExactIn => Amounts::ExactIn {
                        amount_in: 1_000_000,
                        min_out: 0,
                    },
                    Mode::ExactOut => Amounts::ExactOut {
                        amount_out: 1_000,
                        max_in: 1_000_000_000,
                    },
                };
                let leg = by_hand(&mut bench, &own, buy, amounts);
                let why = bench.run(&leg).err().unwrap_or_else(|| {
                    panic!("{what}: the program ran a swap on a migrated curve")
                });
                assert!(
                    is_the_venues(&why, &program::PROGRAM, POOL_MIGRATED),
                    "{what}: {why}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!(refused, 8, "swaps on migrated curves refused by both");
}

/// **A minimum of zero is the request's, and the program takes it**: the
/// leg writes it, each way, and the program runs the swap and pays the
/// quote. A swap too small to pay an atom has no quote, and the program
/// refuses it at a minimum of zero too: an output must be above zero.
#[test]
fn a_minimum_of_zero_is_the_requests_and_the_program_takes_it() {
    let (mut ran_all, mut nothing) = (0, 0);
    for (name, case, fresh) in states() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let what = format!("{name}: {amount} of {input}");
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, amount, 0, Mode::ExactIn);
            assert_eq!(req.min_out(), 0);
            let sent = swap(&mut bench, &*pool, &req).unwrap();
            let at = usize::from(trade::SECOND_AMOUNT_AT);
            assert_eq!(sent.leg.swap.data[at..at + 8], [0; 8], "{what}");
            let ran = sent.ran().unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(pays),
                "{what}"
            );
            ran_all += 1;
            // The smallest input there is pays nothing, and is refused.
            if quote(&fresh, &*pool, &input, 1, Mode::ExactIn, Walk::WIDEST).is_err() {
                let mut bench = fresh.clone();
                let req = request(&bench, &*pool, &input, 1, 0, Mode::ExactIn);
                let why = swap(&mut bench, &*pool, &req)
                    .unwrap()
                    .outcome
                    .err()
                    .unwrap_or_else(|| panic!("{what}: an atom ran"));
                assert!(
                    is_the_venues(&why, &program::PROGRAM, REQUIRE_GT) || why.contains("Panicked"),
                    "{what}: {why}"
                );
                nothing += 1;
            }
        }
    }
    assert_eq!(
        (ran_all, nothing),
        (33, 33),
        "swaps at a minimum of zero, swaps of an atom refused"
    );
}

/// **A leg for another wallet pays that wallet**, each way and in each
/// mode: the program pays into the token account its instruction names,
/// whoever owns it.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let (mut paid_all, mut no_price) = (0, 0);
    for (name, case, fresh) in states() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            assert!(
                MODULE.info().pays_another_wallet(&pair, &input),
                "{name}: {input}"
            );
            let what = format!("{name}: {input} for another wallet");
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                no_price += 1;
                continue;
            };
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let (amount_in, amount_out) = match mode {
                    Mode::ExactIn => (amount, pays),
                    Mode::ExactOut => (
                        quote(&fresh, &*pool, &input, pays, mode, Walk::WIDEST)
                            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"))
                            .amount,
                        pays,
                    ),
                };
                let mut bench = fresh.clone();
                let mut req = request(&bench, &*pool, &input, amount_in, amount_out, mode);
                req.recipient = ANOTHER;
                one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
                    .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount_in, amount_out))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                let paid = ran.outcome.tokens[&ran.leg.destination]
                    .1
                    .unwrap_or_else(|| panic!("{what}: the destination is no token account"));
                assert_eq!(paid.owner, ANOTHER, "{what}: whose account was paid");
                assert_eq!(paid.amount, amount_out, "{what}: what it was paid");
                assert_eq!(
                    -ran.outcome.token_delta(&ran.leg.source),
                    i128::from(amount_in),
                    "{what}: what the trader paid"
                );
                paid_all += 1;
            }
        }
    }
    assert_eq!(
        (paid_all, no_price),
        (66, 3),
        "legs for another wallet, ways with no price"
    );
}

/// The rent of a fee vault of the curve's quote, at the bench's rate: the
/// program's own account of it, as long as the vault it creates.
fn vault_rent(bench: &Bench, len: usize) -> u64 {
    let rate = dad_token::rent::rate(&bench.account(&RENT_SYSVAR).unwrap().data).unwrap();
    dad_token::rent::exempt(len, rate)
}

/// The length of a fee vault of the curve's quote: one on chain, else the
/// one a swap creates. Since the vaults moved to prefixed addresses
/// (2026-12-07) most curves have one or neither yet.
fn vault_len(bench: &Bench, pool: &dyn Pool, vaults: &[Address; 2]) -> usize {
    if let Some(vault) = vaults.iter().find_map(|vault| bench.account(vault)) {
        return vault.data.len();
    }
    let pair = pool.pair();
    let mut bench = bench.clone();
    let input = [pair.quote.mint, pair.base.mint]
        .into_iter()
        .find(|input| priced(&bench, pool, input).is_some())
        .expect("a curve that trades");
    let (amount, _) = priced(&bench, pool, &input).unwrap();
    let req = request(&bench, pool, &input, amount, 1, Mode::ExactIn);
    swap_alone(&mut bench, pool, &req).unwrap().ran().unwrap();
    bench.account(&vaults[0]).unwrap().data.len()
}

/// **Another wallet pays**: the fee, the token accounts and the rent of
/// what the swap creates are the payer's, the swap's amounts the trader's,
/// and the two of them are the only signers. Where both fee vaults are
/// there, a swap creates nothing: the leg declares no rent and names
/// nothing to run first. Where one is missing or both are, the swap
/// creates them with the trader's lamports, and the leg has the payer send
/// the trader that rent first, to the lamport: the trader's lamports are
/// as they were, and each vault is created at the rent the leg declared,
/// as long as the module says. A caller that does not hold a vault, or
/// the `Rent` sysvar, has no leg for another payer, and is told which.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let (mut ran_all, mut created, mut not_held) = (0, 0, 0);
    for (name, case, fresh) in states() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        let vaults = [own.platform_fee_vault(), own.creator_fee_vault()];
        for removed in [vec![], vec![vaults[0]], vec![vaults[1]], vaults.to_vec()] {
            // The vaults taken off, and those the chain does not have.
            let missing: Vec<Address> = vaults
                .into_iter()
                .filter(|vault| removed.contains(vault) || fresh.account(vault).is_none())
                .collect();
            for input in [pair.quote.mint, pair.base.mint] {
                let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                    continue;
                };
                let quote_len = vault_len(&fresh, &*pool, &vaults);
                for (mode, amount, payer) in [
                    (Mode::ExactIn, amount, wallet(3)),
                    (Mode::ExactOut, pays, wallet(3)),
                    (Mode::ExactIn, amount, fresh.trader),
                ] {
                    let what = format!(
                        "{name}: {amount} of {input}, {mode:?}, {} missing, paid by {payer}",
                        missing.len()
                    );
                    let mut bench = fresh.clone();
                    for vault in &missing {
                        remove(&mut bench, vault);
                    }
                    bench.payer = payer;
                    let sponsored = payer != bench.trader;
                    let trader = bench.trader;
                    let lamports = bench.account(&trader).unwrap().lamports;
                    let req = request(&bench, &*pool, &input, amount, 1, mode);
                    let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                    let rent = if missing.is_empty() {
                        0
                    } else {
                        // What the module says a vault is, held below to
                        // what the program creates.
                        vault_rent(&bench, quote_len) * missing.len() as u64
                    };
                    assert_eq!(leg.payer_rent, rent, "{what}: the rent declared");
                    assert_eq!(
                        leg.before.len(),
                        usize::from(rent != 0 && sponsored),
                        "{what}"
                    );
                    held(&name, &case, &mut bench, &input, amount, mode);
                    if sponsored {
                        assert_eq!(
                            bench.account(&trader).unwrap().lamports,
                            lamports,
                            "{what}: the trader's lamports"
                        );
                    }
                    for vault in &missing {
                        let made = bench.account(vault).unwrap();
                        // A vault of wrapped SOL holds its balance in
                        // lamports beside its rent.
                        let native = dad_token::account::decode(&made.data, &made.owner)
                            .unwrap()
                            .mint
                            == dad_token::address::WRAPPED_SOL_MINT;
                        let at_rent =
                            made.lamports - if native { balance(&bench, vault) } else { 0 };
                        assert_eq!(
                            (made.data.len(), at_rent),
                            (quote_len, rent / missing.len() as u64),
                            "{what}: {vault} as created"
                        );
                        created += 1;
                    }
                    ran_all += 1;
                }
                // Not held: the vault, or the rate of a vault to create.
                let mut bench = fresh.clone();
                for vault in &missing {
                    remove(&mut bench, vault);
                }
                bench.payer = wallet(3);
                let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                for unknown in vaults.iter().chain(missing.first().map(|_| &RENT_SYSVAR)) {
                    if missing.is_empty() && *unknown == RENT_SYSVAR {
                        continue;
                    }
                    let chain = bench.chain();
                    let held_less = Without(chain, *unknown);
                    assert_eq!(
                        pool.leg(&req, &held_less, &bench.clock()),
                        Err(Decline::NotHeld(*unknown)),
                        "{name}: {unknown} not held, another payer"
                    );
                    not_held += 1;
                }
            }
        }
    }
    assert_eq!(
        (ran_all, created, not_held),
        (396, 396, 363),
        "swaps another wallet paid for, fee vaults created, legs declined for an account not held"
    );
}

/// [`with_input`], with the leg's token accounts made first, in a
/// transaction of their own, and the leg sent alone: a caller that holds
/// them sends no creation beside it, and the creation of an account that
/// is there burns compute `dad-tx` does not count (the page of the bench).
fn with_input_alone(
    bench: &mut Bench,
    pool: &dyn Pool,
    req: &LegReq,
    amount: u64,
) -> Result<Ran, String> {
    let loose = LegReq {
        amount_out: 1,
        ..*req
    };
    let side = pool.pair().side(&req.input).expect("a mint of the pool");
    let trader = bench.trader;
    bench.fund(
        &trader,
        &side.mint,
        &side.token_program,
        amount.max(req.amount_in),
    )?;
    let mut leg = pool
        .leg(&loose, &bench.chain(), &bench.clock())
        .map_err(|decline| format!("no leg: {decline}"))?;
    bench.create_token_accounts(&leg)?;
    let at = usize::from(leg.amount_in_at.ok_or("the leg's data goes verbatim")?);
    let place = leg
        .swap
        .data
        .get_mut(at..at + 8)
        .ok_or("the leg says its input is past its data")?;
    if place != req.amount_in.to_le_bytes() {
        return Err("the leg's input is not where the leg says".into());
    }
    place.copy_from_slice(&amount.to_le_bytes());
    let outcome = bench.run_alone(&leg)?;
    Ok(Ran {
        leg,
        outcome,
        creations: Vec::new(),
    })
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program takes, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut ran_all, mut no_price) = (0, 0);
    for (name, case, fresh) in states() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, built_for, written) in [
            (pair.quote.mint, 10_000_000u64, 3_333_333u64),
            (pair.quote.mint, 1_000_000, 4_000_000),
            (pair.base.mint, 9_000_000_000, 2_000_000_000),
            (pair.base.mint, 1_000_000_000, 5_000_000_000),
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
            let ran = with_input_alone(&mut bench, &*pool, &req, written)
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
    assert_eq!(
        (ran_all, no_price),
        (62, 10),
        "legs run with another input, without a price"
    );
}

/// **A leg sent alone is run with the flags its leg gives.** With the
/// wallet's token accounts there before it and nothing beside the leg, an
/// account is writable only where the swap's own instruction says so:
/// each way and in each mode the program runs it and pays the quote to the
/// atom. And the leg names writable nothing the swap does not write: with
/// any one of those accounts named read-only, the swap is refused.
#[test]
fn a_swap_sent_alone_is_run_with_the_flags_its_leg_gives() {
    let (mut ran_all, mut refused, mut unwritten, mut no_price) = (0, 0, 0, 0);
    let mut why_refused = std::collections::BTreeMap::new();
    for (name, case, fresh) in states() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                no_price += 1;
                continue;
            };
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let what = format!("{name}: {amount} of {input}, {mode:?}, alone");
                let (amount_in, amount_out) = match mode {
                    Mode::ExactIn => (amount, pays),
                    Mode::ExactOut => {
                        let takes = quote(&fresh, &*pool, &input, pays, mode, Walk::WIDEST)
                            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                        (takes.amount, pays)
                    }
                };
                let mut bench = fresh.clone();
                let req = request(&bench, &*pool, &input, amount_in, amount_out, mode);
                let ran = swap_alone(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert!(ran.leg.before.is_empty(), "{what}");
                assert_eq!(ran.created(), 0, "{what}");
                holds(&bench, &case, &*pool, &req, &ran, (amount_in, amount_out))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(
                    (
                        -ran.outcome.token_delta(&ran.leg.source),
                        ran.outcome.token_delta(&ran.leg.destination)
                    ),
                    (i128::from(amount_in), i128::from(amount_out)),
                    "{what}"
                );
                ran_all += 1;
                if mode == Mode::ExactOut {
                    continue;
                }
                // The curve, the wallet's two token accounts, the two
                // vaults and the two fee vaults: each is written, and
                // none can be named read-only.
                let quoted =
                    quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
                let shares = typed(&fresh, &case)
                    .rates(&fresh.chain())
                    .unwrap()
                    .split(quoted.fee_amount)
                    .unwrap();
                let writable: Vec<Address> = ran
                    .leg
                    .swap
                    .accounts
                    .iter()
                    .filter(|meta| meta.is_writable && !meta.is_signer)
                    .map(|meta| meta.pubkey)
                    .collect();
                assert_eq!(writable.len(), 7, "{what}");
                for account in writable {
                    let mut bench = fresh.clone();
                    let side = pair.side(&input).unwrap();
                    let trader = bench.trader;
                    bench
                        .fund(&trader, &input, &side.token_program, amount_in)
                        .unwrap();
                    bench.create_token_accounts(&ran.leg).unwrap();
                    let mut leg = ran.leg.clone();
                    for meta in leg.swap.accounts.iter_mut() {
                        if meta.pubkey == account {
                            meta.is_writable = false;
                        }
                    }
                    let at = ran
                        .leg
                        .swap
                        .accounts
                        .iter()
                        .position(|m| m.pubkey == account)
                        .unwrap();
                    // A fee vault the swap pays no share into is not
                    // written, and runs read-only, where it is there: one
                    // the chain lacks is created by the swap.
                    let unpaid = fresh.account(&account).is_some()
                        && ((at == 16 && shares.platform == 0)
                            || (at == 17 && shares.creator == 0));
                    let Err(why) = bench.run_alone(&leg) else {
                        assert!(unpaid, "{what}: the swap ran with {account} read-only");
                        unwritten += 1;
                        continue;
                    };
                    assert!(
                        !unpaid,
                        "{what}: {account}, which is paid nothing, read-only: {why}"
                    );
                    // The program's own check for the accounts of its
                    // instruction, and the runtime's for a fee vault the
                    // token program is asked to credit.
                    let kind = if is_the_venues(&why, &program::PROGRAM, NOT_MUTABLE) {
                        assert!((4..=8).contains(&at), "{what}: {at}: {why}");
                        "ConstraintMut"
                    } else {
                        assert!(
                            (at == 16 || at == 17) && why.contains("PrivilegeEscalation"),
                            "{what}: {at}: {why}"
                        );
                        "PrivilegeEscalation"
                    };
                    *why_refused.entry((at, kind)).or_insert(0u32) += 1;
                    refused += 1;
                }
            }
        }
    }
    println!("{why_refused:?}");
    assert_eq!(
        (ran_all, refused, unwritten, no_price),
        (66, 192, 39, 3),
        "swaps sent alone, refused with an account read-only, run with a fee vault paid nothing \
         read-only, ways with no price"
    );
}

/// **The accounts a leg names are the ones the program takes**: with
/// another account in the place of each the program checks, the swap is
/// refused, one curve under each quote program.
#[test]
fn a_swap_with_another_account_in_the_place_of_one_is_refused() {
    let mut refused = 0;
    let mut seen = std::collections::BTreeSet::new();
    for (name, case, fresh) in recorded(CASES) {
        if !trades(&fresh, &case) {
            continue;
        }
        let own = typed(&fresh, &case);
        if !seen.insert(own.pair().quote.token_program) {
            continue;
        }
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let (amount, pays) = priced(&fresh, &*pool, &pair.quote.mint).unwrap();
        let req = request(
            &fresh,
            &*pool,
            &pair.quote.mint,
            amount,
            pays,
            Mode::ExactIn,
        );
        let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
        // The authority, the two configs, the curve, the two vaults, the
        // two mints, the event authority, the program, the System program
        // and the two fee vaults.
        for at in [1usize, 2, 3, 4, 7, 8, 9, 10, 13, 14, 15, 16, 17] {
            let mut bench = fresh.clone();
            let trader = bench.trader;
            bench
                .fund(&trader, &pair.quote.mint, &pair.quote.token_program, amount)
                .unwrap();
            let mut other = leg.clone();
            // Another account of the case, of the program's or a vault's
            // kind where there is one: the other vault, the other config.
            let stand_in = match at {
                2 => leg.swap.accounts[3].pubkey,
                3 => leg.swap.accounts[2].pubkey,
                7 => leg.swap.accounts[8].pubkey,
                8 => leg.swap.accounts[7].pubkey,
                9 => leg.swap.accounts[10].pubkey,
                10 => leg.swap.accounts[9].pubkey,
                16 => leg.swap.accounts[17].pubkey,
                17 => leg.swap.accounts[16].pubkey,
                _ => ANOTHER,
            };
            other.swap.accounts[at].pubkey = stand_in;
            let why = bench
                .run(&other)
                .err()
                .unwrap_or_else(|| panic!("{name}: the swap ran with account {at} replaced"));
            assert!(
                is_an_error_of(&why, &program::PROGRAM)
                    || why.contains("MissingAccount")
                    || why.contains("IncorrectProgramId")
                    || why.contains("InvalidAccountData")
                    || why.contains("Panicked"),
                "{name}: account {at}: {why}"
            );
            refused += 1;
        }
    }
    assert_eq!(refused, 26, "swaps refused with an account replaced");
}

/// **The pool a complete curve migrates into is where the module says**,
/// on the recorded curves that migrated: the account at that address is
/// the CPMM program's, the CPMM module opens it as a pool of the curve's
/// two mints, and its address is the one that module's own derivation
/// gives for the config the curve's platform names, which is the CPMM
/// program's account.
#[test]
fn the_pool_a_migration_creates_is_where_the_module_says() {
    let mut found = 0;
    for (name, case, fresh) in recorded(CASES) {
        let own = typed(&fresh, &case);
        if own.state().status != 2 {
            continue;
        }
        let (cpmm, successor) = own
            .successor()
            .unwrap_or_else(|| panic!("{name}: no successor"));
        assert_eq!(cpmm, dad_venue_raydium_cpmm::program::PROGRAM, "{name}");
        let config = own.platform().cpswap_config;
        assert_eq!(
            dad_venue_raydium_cpmm::program::pool(
                &config,
                &own.pair().base.mint,
                &own.pair().quote.mint
            ),
            Some(successor),
            "{name}: the CPMM module's own derivation"
        );
        assert_eq!(
            case.accounts[&config].owner,
            dad_venue_raydium_cpmm::program::PROGRAM,
            "{name}: the config"
        );
        let account = &case.accounts[&successor];
        assert_eq!(account.owner, cpmm, "{name}");
        let opened = dad_venue_raydium_cpmm::MODULE
            .open(&Candidate::account(successor), &fresh.chain())
            .unwrap_or_else(|refusal| panic!("{name}: the CPMM module: {refusal}"));
        let pair = opened.pair();
        let mut theirs = [pair.base.mint, pair.quote.mint];
        let mut ours = [own.pair().base.mint, own.pair().quote.mint];
        theirs.sort();
        ours.sort();
        assert_eq!(theirs, ours, "{name}: the mints of the pool migrated into");
        found += 1;
    }
    assert_eq!(found, 2, "migrations held to the chain");
}

/// **A coin's curve in wrapped SOL is found from the coin alone**
/// (`Venue::derive`), on every recorded curve of that quote: the
/// candidate the module derives is the curve, and opens. A curve quoted
/// in another token is at the address of its coin and that token, which
/// the coin alone does not give.
#[test]
fn a_coin_is_found_from_its_mint_where_its_quote_is_wrapped_sol() {
    let (mut derived, mut other) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let own = typed(&fresh, &case);
        let coin = own.pair().base.mint;
        let candidates = MODULE.derive(&coin);
        assert_eq!(candidates.len(), 1, "{name}");
        assert_eq!(candidates[0].mint, Some(coin), "{name}");
        assert_eq!(
            program::pool(&coin, &own.pair().quote.mint),
            Some(key),
            "{name}"
        );
        if own.pair().quote.mint == dad_token::address::WRAPPED_SOL_MINT {
            assert_eq!(candidates[0].pool, key, "{name}");
            let pool = MODULE
                .open(&candidates[0], &fresh.chain())
                .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
            assert_eq!(pool.key(), key, "{name}");
            derived += 1;
        } else {
            assert_ne!(candidates[0].pool, key, "{name}");
            other += 1;
        }
    }
    assert_eq!(
        (derived, other),
        (6, 5),
        "curves found from their coin, curves of another quote"
    );
}

/// **The builds and the images**: the venue's program in every case is a
/// build the module's `proved` lists, deployed no later than the case's
/// slot; `proved` lists no other; and every program the cases hold is as
/// long on chain as the module and `dad-tx` declare.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    let mut images = 0;
    let mut cases_ran = std::collections::BTreeSet::new();
    for (name, case, _) in recorded(CASES) {
        for (program, build) in &case.programs {
            assert!(build.deployed_slot <= case.slot, "{name}: {program}");
        }
        let ran = case
            .programs
            .get(&info.program)
            .unwrap_or_else(|| panic!("{name}: the venue's program is not in the case"));
        cases_ran.insert((info.program, ran.sha256, ran.deployed_slot));
        assert!(
            info.proved.iter().any(|build| build.program == info.program
                && build.sha256 == ran.sha256
                && build.deployed_slot == ran.deployed_slot),
            "{name}: deployed at {} with SHA-256 {} is not in the module's `proved`",
            ran.deployed_slot,
            ran.sha256_hex()
        );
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
    assert_eq!(images, 44, "images held to the chain's");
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
        (1, 1),
        "builds the module names, builds the cases ran"
    );
    assert_eq!(info.program, program::PROGRAM);
}

/// **The module registers beside the others**, and a curve's account and
/// its two configs are told for what they are by this module alone: a
/// CPMM pool's account has the curve's first bytes, and its owner tells
/// them apart.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_meteora_dbc::MODULE,
        &dad_venue_orca_whirlpool::MODULE,
        &dad_venue_pumpfun::MODULE,
        &dad_venue_pumpswap::MODULE,
        &dad_venue_raydium_clmm::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
        &dad_venue_raydium_v4::MODULE,
    ])
    .unwrap();
    let (_, case, fresh) = recorded("raydium-launchlab-migrated").remove(0);
    let own = typed(&fresh, &case);
    for (address, role, program) in [
        (pool_of(&case), Role::Pool, program::PROGRAM),
        (own.state().global_config, Role::Config, program::PROGRAM),
        (own.state().platform_config, Role::Config, program::PROGRAM),
        (
            own.successor().unwrap().1,
            Role::Pool,
            dad_venue_raydium_cpmm::program::PROGRAM,
        ),
    ] {
        let account = &case.accounts[&address];
        let roles: Vec<(Address, Role)> = registry
            .roles(&account.owner, &account.data)
            .map(|(venue, role)| (venue.info().program, role))
            .collect();
        assert_eq!(roles, [(program, role)], "{address}");
    }
    assert!(std::ptr::eq(
        registry.by_program(&program::PROGRAM).unwrap().info(),
        MODULE.info()
    ));
}

/// **What an amount is worth at the curve's price is what small swaps
/// come to on the program** ([`Pool::at_spot`]). On every state and each
/// way, over five sizes from a thousand times the first the curve prices
/// down to a ten-thousandth of it, the program pays the quote of each and
/// the quote is no more than the answer, and the same swap asked for one
/// atom more than the answer is refused by the program; a pinned swap of
/// what the program paid takes no less than the answer says that costs.
/// At the nearest of the sizes the program pays the answer to a part in a
/// thousand. And where no mint withholds, the answer is the one rounding,
/// up, of the amount at the rate of the reserves the program wrote into
/// the curve and the three rates of its configs, multiplied out.
#[test]
fn what_an_amount_is_worth_at_the_curves_price_is_what_small_swaps_come_to() {
    let (mut held_to, mut near, mut worked) = (0, 0, 0);
    for (name, case, fresh) in states() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let own = typed(&fresh, &case);
        let rates: Rates = own.rates(&fresh.chain()).unwrap();
        let withholds = |side: &dad_venue::Side| {
            dad_token::mint::transfer_fee(&fresh.chain(), &side.mint, &side.token_program)
                .unwrap()
                .is_some()
        };
        let plain = !withholds(&pair.base) && !withholds(&pair.quote);
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            let Some((first, _)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let mut best = (u64::MAX, 0, 0);
            for amount in [
                first * 1_000,
                first * 10,
                first,
                first / 100,
                first / 10_000,
            ] {
                let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    continue;
                };
                let what = format!("{name}: {amount} of {input}");
                let at = |amount: u64, mode: Mode| {
                    pool.at_spot(&query(&fresh.chain(), &fresh.clock(), &input, amount, mode))
                        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"))
                };
                let worth = at(amount, Mode::ExactIn);
                let mut bench = fresh.clone();
                let done = held(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
                assert_eq!(done.received, quoted.amount, "{what}");
                assert!(
                    done.received <= worth,
                    "{what}: {} over {worth}",
                    done.received
                );
                refuses_more(&fresh, &*pool, &input, amount, worth + 1)
                    .unwrap_or_else(|why| panic!("{what}: asked {}: {why}", worth + 1));
                let cost = at(done.received, Mode::ExactOut);
                let pinned = quote(
                    &fresh,
                    &*pool,
                    &input,
                    done.received,
                    Mode::ExactOut,
                    Walk::WIDEST,
                )
                .unwrap();
                assert!(
                    cost <= pinned.amount,
                    "{what}: {cost} over {}",
                    pinned.amount
                );
                if plain {
                    // The program's own numbers: the reserves it wrote,
                    // the rates of the configs.
                    let s = state(&fresh, &pool.key());
                    let quote_reserve = u128::from(s.virtual_quote) + u128::from(s.real_quote);
                    let base_reserve = u128::from(s.virtual_base - s.real_base);
                    let kept = u128::from(1_000_000 - rates.total().unwrap());
                    let (per_in, per_out) = if buy {
                        (base_reserve, quote_reserve)
                    } else {
                        (quote_reserve, base_reserve)
                    };
                    assert_eq!(
                        is_the_rounding(
                            (worth, 1_000_000),
                            (amount, kept),
                            (per_in, 1),
                            (per_out, 1),
                            true
                        ),
                        Some(true),
                        "{what}: the rate of the program's numbers"
                    );
                    worked += 1;
                }
                if worth - done.received < best.0 {
                    best = (worth - done.received, worth, done.received);
                }
                held_to += 1;
            }
            assert!(
                u128::from(best.1 - best.2) * 1_000 <= u128::from(best.1).max(1_000),
                "{name}: {input}: {best:?}"
            );
            near += 1;
        }
    }
    assert_eq!(
        (held_to, near, worked),
        (138, 33, 106),
        "swaps held under the price and refused past it, ways that came to it, answers worked \
         from the program's numbers"
    );
}

/// **A leg declares what its swap burns, and little more.** Every swap of
/// every proof is held to its leg declaring no less than its instruction
/// burnt; this one counts it, on every state, each way and in each mode,
/// over amounts each four times the one before, from four atoms to past
/// what the curve takes. It holds them to no more than three times the
/// burn, and says how far over the legs were.
#[test]
fn a_leg_declares_what_its_swap_burns_and_little_more() {
    let (mut swaps, mut most, mut least_over, mut most_over) = (0, 0, u64::MAX, 0);
    let mut most_times = 0;
    for (name, case, fresh) in states() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let mut amount = 1u64;
                while amount < u64::MAX / 16 {
                    amount *= 4;
                    let Ok(quoted) = quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST)
                    else {
                        continue;
                    };
                    let (amount_in, amount_out) = match mode {
                        Mode::ExactIn => (amount, quoted.amount),
                        Mode::ExactOut => (quoted.amount, amount),
                    };
                    let mut bench = fresh.clone();
                    let req = request(&bench, &*pool, &input, amount_in, amount_out, mode);
                    let ran = swap_alone(&mut bench, &*pool, &req)
                        .unwrap()
                        .ran()
                        .unwrap_or_else(|why| panic!("{name}: {amount}: {why}"));
                    let (burnt, declared) = (ran.leg_units(), u64::from(ran.leg.compute_units));
                    assert!(
                        burnt <= declared,
                        "{name}: {amount} {mode:?}: {burnt} over {declared}"
                    );
                    assert!(
                        declared <= 3 * burnt,
                        "{name}: {amount}: {declared} for {burnt}"
                    );
                    most = most.max(burnt);
                    least_over = least_over.min(declared - burnt);
                    most_over = most_over.max(declared - burnt);
                    most_times = most_times.max(declared * 100 / burnt);
                    swaps += 1;
                }
            }
        }
    }
    println!(
        "{swaps} swaps, the most burnt {most}, declared {least_over} to {most_over} over, \
         {most_times} hundredths of it at most"
    );
    assert_eq!(
        (swaps, most, least_over, most_over, most_times),
        (1176, 58_705, 8_834, 28_192, 155),
        "swaps held to their legs' compute, the most one burnt, how far over their burn their \
         legs declared, and in hundredths of the burn at the most"
    );
}

/// **A curve of a fixed price, of a line, or of a kind the module does
/// not know is not opened**: none is on chain, no config of either named
/// kind is, and the module prices neither. Written into the global config
/// of a recorded curve, the program trades the curve on another formula
/// for each of the two named kinds, and takes any other byte as the
/// constant product: it pays the module's quote of the curve as it was.
/// The module's refusal is its own, and the page says so.
#[test]
fn a_curve_of_another_kind_is_not_opened() {
    let mut written = 0;
    let (_, case, fresh) = recorded("raydium-launchlab-sol").remove(0);
    let own = typed(&fresh, &case);
    let pool = open(&fresh, &case);
    let product = quote(
        &fresh,
        &*pool,
        &own.pair().quote.mint,
        1_000_000_000,
        Mode::ExactIn,
        Walk::WIDEST,
    )
    .unwrap()
    .amount;
    for kind in [1u8, 2, 3, u8::MAX] {
        let mut bench = fresh.clone();
        write(&mut bench, &own.state().global_config, 16, &[kind]);
        assert!(
            matches!(
                MODULE.open(&Candidate::account(pool_key(own.state())), &bench.chain()),
                Err(Refusal::Unsupported(_))
            ),
            "kind {kind}"
        );
        let leg = by_hand(
            &mut bench,
            &own,
            true,
            Amounts::ExactIn {
                amount_in: 1_000_000_000,
                min_out: 0,
            },
        );
        let paid = bench
            .run(&leg)
            .unwrap_or_else(|why| panic!("kind {kind}: {why}"))
            .token_delta(&leg.destination);
        if kind <= 2 {
            assert_ne!(paid, i128::from(product), "kind {kind}");
        } else {
            assert_eq!(paid, i128::from(product), "kind {kind}");
        }
        written += 1;
    }
    assert_eq!(written, 4, "kinds written");
}

/// Where the value of a mint's extension of `kind` starts in its bytes.
fn extension_at(data: &[u8], kind: u16) -> Option<usize> {
    let mut at = 166;
    while at + 4 <= data.len() {
        let found = u16::from_le_bytes([data[at], data[at + 1]]);
        let len = usize::from(u16::from_le_bytes([data[at + 2], data[at + 3]]));
        if found == kind {
            return Some(at + 4);
        }
        at += 4 + len;
    }
    None
}

/// **A quote mint its issuer pauses does not trade**: on the recorded
/// curves quoted in a pausable mint of Token-2022, with the mint written
/// paused, the module answers `inactive` each way, and the token program
/// refuses the program's transfer of it.
#[test]
fn a_paused_quote_mint_does_not_trade() {
    let mut refused = 0;
    for (name, case, fresh) in recorded(CASES) {
        if !trades(&fresh, &case) {
            continue;
        }
        let own = typed(&fresh, &case);
        let quote_side = own.pair().quote;
        let data = fresh.account(&quote_side.mint).unwrap().data;
        let Some(at) = extension_at(&data, 26) else {
            continue;
        };
        let mut bench = fresh.clone();
        write(&mut bench, &quote_side.mint, at + 32, &[1]);
        let pool = open(&bench, &case);
        // The curve's bytes trade: another account stops it.
        trades_by_its_bytes(&MODULE, &bench, &*pool, true, &name)
            .unwrap_or_else(|why| panic!("{why}"));
        for (input, buy) in [(quote_side.mint, true), (own.pair().base.mint, false)] {
            assert_eq!(
                quote(
                    &bench,
                    &*pool,
                    &input,
                    1_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                Err(Refusal::Inactive("a mint of the curve is paused")),
                "{name}"
            );
            let mut paused = bench.clone();
            let leg = by_hand(
                &mut paused,
                &own,
                buy,
                Amounts::ExactIn {
                    amount_in: 1_000_000_000,
                    min_out: 0,
                },
            );
            let why = paused
                .run(&leg)
                .err()
                .unwrap_or_else(|| panic!("{name}: a paused mint moved"));
            assert!(is_an_error_of(&why, &TOKEN_2022_PROGRAM), "{name}: {why}");
            refused += 1;
        }
    }
    assert_eq!(refused, 4, "swaps of a paused mint refused by both");
}

/// **A fee vault's address funded before the vault exists is a vault the
/// swap creates, at what its lamports lack of the rent.** Anyone can send
/// lamports to an address: what is there is then an account of the System
/// program with lamports and no data, and the program creates the vault
/// over it, taking from the wallet that signs only what those lamports
/// lack of the rent. On every state, each fee vault's address funded with
/// one lamport, with just the rent and with more than it, each way and
/// for each payer: the leg declares what the vault lacks, has another
/// payer send the trader that much first, and declares the creation's
/// compute; the program creates the vault as long as the module says,
/// holding the rent at least; and everything a swap is held to holds,
/// the trader's lamports as they were where another wallet pays. The
/// contract's check of an address of lamports alone (`check::funded`)
/// holds each leg, for its payer and for another, at each address its
/// leg names that holds nothing a program made.
#[test]
fn a_fee_vault_funded_before_it_exists_is_created_at_what_it_lacks() {
    let (mut ran_all, mut created, mut lacked) = (0, 0, 0);
    let mut checked = check::FundedHeld::default();
    for (name, case, fresh) in states() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        let vaults = [own.platform_fee_vault(), own.creator_fee_vault()];
        if !trades(&fresh, &case) {
            continue;
        }
        let len = vault_len(&fresh, &*pool, &vaults);
        let rent = vault_rent(&fresh, len);
        for (at, vault) in vaults.into_iter().enumerate() {
            // The other vault, where the chain does not have it, is
            // created by the same swap at its rent.
            let other = if fresh.account(&vaults[1 - at]).is_none() {
                rent
            } else {
                0
            };
            for funded in [1, rent, rent + 1_000_000] {
                for input in [pair.quote.mint, pair.base.mint] {
                    let Some((amount, _)) = priced(&fresh, &*pool, &input) else {
                        continue;
                    };
                    for payer in [fresh.trader, wallet(3)] {
                        let what = format!(
                            "{name}: {vault} funded with {funded}, {amount} of {input}, paid by {payer}"
                        );
                        let mut bench = fresh.clone();
                        bench
                            .svm
                            .set_account(
                                vault,
                                solana_account::Account {
                                    lamports: funded,
                                    data: Vec::new(),
                                    owner: Address::default(),
                                    executable: false,
                                    rent_epoch: 0,
                                },
                            )
                            .unwrap();
                        bench.payer = payer;
                        let trader = bench.trader;
                        let lamports = bench.account(&trader).unwrap().lamports;
                        let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                        let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                        let found =
                            check::funded(&*pool, &req, &ANOTHER, &bench.chain(), &bench.clock())
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                        checked.addresses += found.addresses;
                        checked.created += found.created;
                        let lacks = rent.saturating_sub(funded);
                        assert_eq!(leg.payer_rent, lacks + other, "{what}: the rent declared");
                        assert_eq!(
                            leg.before.len(),
                            usize::from(lacks + other != 0 && payer != trader),
                            "{what}"
                        );
                        held(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
                        if payer != trader {
                            assert_eq!(
                                bench.account(&trader).unwrap().lamports,
                                lamports,
                                "{what}: the trader's lamports"
                            );
                        }
                        let made = bench.account(&vault).unwrap();
                        assert_eq!(made.data.len(), len, "{what}: the vault's length");
                        assert!(made.lamports >= rent, "{what}: the vault's rent");
                        created += 1;
                        lacked += u32::from(lacks != 0);
                        ran_all += 1;
                    }
                }
            }
        }
    }
    assert_eq!(
        (ran_all, created, lacked),
        (396, 396, 132),
        "swaps over a funded vault's address, vaults created, of which the swap paid rent"
    );
    assert_eq!(
        (checked.addresses, checked.created),
        (1512, 792),
        "addresses of lamports alone held by the contract's check, of which the leg creates an \
         account at"
    );
}

/// A swap of `amount` of `input` with its input pinned, sent alone on a
/// copy of `bench`: what its instruction burnt, and what its leg declared.
fn burnt_and_declared(
    bench: &Bench,
    case: &Case,
    input: &Address,
    amount: u64,
) -> Option<(u64, u64)> {
    let pool = open(bench, case);
    let quoted = quote(bench, &*pool, input, amount, Mode::ExactIn, Walk::WIDEST).ok()?;
    let mut bench = bench.clone();
    let req = request(&bench, &*pool, input, amount, quoted.amount, Mode::ExactIn);
    let ran = swap_alone(&mut bench, &*pool, &req).ok()?.ran().ok()?;
    Some((ran.leg_units(), u64::from(ran.leg.compute_units)))
}

/// **Each part of what a leg declares covers what it adds on the
/// program.** The same swap, of the same amount, sent alone on two
/// states that differ in one part only, burns the more by no more than
/// its leg declares the more: with the platform's fee paid into its vault
/// and with the platform's rate written to nothing; with each fee vault
/// there, missing, and at an address that holds a lamport. On every
/// state, each way, at a million atoms, a billion and a hundred billion.
/// It holds the parts a whole swap's margin could hide: the fee paid into
/// a vault under each quote program and under a quote that withholds,
/// and the creation of a vault, plain and over lamports, under each.
#[test]
fn each_part_of_a_legs_compute_covers_what_it_adds() {
    let (mut transfers, mut creations, mut funded) = (0, 0, 0);
    let mut closest = [u64::MAX; 3];
    for (name, case, fresh) in states() {
        let own = typed(&fresh, &case);
        let pair = own.pair();
        let platform = own.state().platform_config;
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in [1_000_000u64, 1_000_000_000, 100_000_000_000] {
                let Some(with) = burnt_and_declared(&fresh, &case, &input, amount) else {
                    continue;
                };
                let what = format!("{name}: {amount} of {input}");
                let more =
                    |other: (u64, u64), base: (u64, u64), part: usize, closest: &mut [u64; 3]| {
                        let burnt = other.0.saturating_sub(base.0);
                        let declared = other.1 - base.1;
                        assert!(
                            burnt <= declared,
                            "{what}: part {part} burnt {burnt} more, declared {declared} more"
                        );
                        closest[part] = closest[part].min(declared - burnt);
                    };
                // The platform's fee into its vault.
                let mut no_fee = fresh.clone();
                write(&mut no_fee, &platform, 104, &0u64.to_le_bytes());
                if let Some(without) = burnt_and_declared(&no_fee, &case, &input, amount) {
                    if with.1 > without.1 {
                        more(with, without, 0, &mut closest);
                        transfers += 1;
                    }
                }
                for vault in [own.platform_fee_vault(), own.creator_fee_vault()] {
                    let mut gone = fresh.clone();
                    remove(&mut gone, &vault);
                    let created = burnt_and_declared(&gone, &case, &input, amount).unwrap();
                    more(created, with, 1, &mut closest);
                    creations += 1;
                    let mut lamport = fresh.clone();
                    lamport
                        .svm
                        .set_account(
                            vault,
                            solana_account::Account {
                                lamports: 1,
                                data: Vec::new(),
                                owner: Address::default(),
                                executable: false,
                                rent_epoch: 0,
                            },
                        )
                        .unwrap();
                    let over = burnt_and_declared(&lamport, &case, &input, amount).unwrap();
                    more(over, created, 2, &mut closest);
                    funded += 1;
                }
            }
        }
    }
    println!("the parts' closest margins: {closest:?}");
    assert_eq!(
        (transfers, creations, funded),
        (69, 156, 156),
        "fees into a vault held, creations held, creations over lamports held"
    );
}
