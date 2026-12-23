//! **The Meteora DLMM module against Meteora's program.**
//!
//! Every recorded pair is opened by the module from the bench's accounts.
//! The module quotes, builds, and the program runs what it built with a
//! slippage of zero: a quote one atom above what the program pays reverts,
//! one atom below fails the comparison. States the chain does not show are
//! written from a recorded pair, each proof saying what it wrote.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, is_an_error_of, is_the_venues, made_for, moves_what_the_leg_says, names, one_atom_short,
    quote, recorded, request, swap, swap_alone, trades_by_its_bytes, unaccounted, with_input, Ran,
};
use dad_conformance::prove::{hex, upgraded};
use dad_conformance::{Bench, Case};
use dad_token::address::TOKEN_2022_PROGRAM;
use dad_tx::budget::{Creation, COMPUTE_UNITS_MOST};
use dad_venue::{
    check, Address, Candidate, LegReq, Mode, Pool, Quoted, Refusal, Role, Venue, Walk,
};
use dad_venue_meteora_dlmm::accounts::{array_of, BinArray, LbPair, PairType};
use dad_venue_meteora_dlmm::program::{self, PROGRAM};
use dad_venue_meteora_dlmm::{ARRAYS_MOST, MODULE};
use solana_account::Account as Stored;

const CASES: &str = "meteora-dlmm-";

/// The amounts every pair is asked for, each way: from an atom to more
/// than any of the recorded pairs holds.
const LADDER: [u64; 9] = [
    1,
    1_000,
    100_000,
    10_000_000,
    1_000_000_000,
    20_000_000_000,
    500_000_000_000,
    10_000_000_000_000,
    1_000_000_000_000_000,
];

/// The program's own errors, by their numbers and the names its log gives
/// them. For a swap past its limit: an exact-in swap that would pay less
/// than its minimum (`ExceededAmountSlippageTolerance`), a pinned output
/// that would take more than its maximum (`InsufficientInAmount`).
const TOO_LITTLE_PAID: u32 = 6_003;
const TOO_MUCH_TAKEN: u32 = 6_104;

/// The program's error for a swap past the limit of `mode`.
fn past_the_limit(mode: Mode) -> u32 {
    match mode {
        Mode::ExactIn => TOO_LITTLE_PAID,
        Mode::ExactOut => TOO_MUCH_TAKEN,
    }
}
/// For a swap it refuses: one that finds no array with liquidity left
/// (`CannotFindNonZeroLiquidityBinArrayId`), one that buys nothing
/// (`InsufficientOutAmount`), a pair that does not trade
/// (`PoolDisabled`), an opening point of no kind it knows
/// (`InvalidActivationType`), a search that needs the bitmap extension it
/// is not given (`BitmapExtensionAccountIsNotProvided`), an array of
/// another pair (`InvalidBinArray`).
const NO_LIQUIDITY_LEFT: u32 = 6_037;
const NOTHING_BOUGHT: u32 = 6_039;
const DISABLED: u32 = 6_042;
const NO_SUCH_ACTIVATION: u32 = 6_058;
const NO_EXTENSION: u32 = 6_036;
/// For a swap that would go past the pair's own last bin
/// (`PairInsufficientLiquidity`).
const PAST_THE_LAST_BIN: u32 = 6_012;
const ANOTHER_PAIRS_ARRAY: u32 = 6_027;
/// By the framework the program is written in: an account it writes named
/// read-only (`ConstraintMut`), the next account it asks for missing
/// (`AccountNotEnoughKeys`), an account that is not the program's
/// (`AccountOwnedByWrongProgram`).
const NOT_WRITABLE: u32 = 2_000;
const NOT_ENOUGH_ACCOUNTS: u32 = 3_005;
const NOT_THE_PROGRAMS: u32 = 3_007;

/// The build deployed at slot 484,841,302, and the one before it.
const BUILDS: [&str; 2] = [
    "54a3415532ebe838778ff29383f6ea3f2e063cb250d39ed1981e8858210e567a",
    "7a03a1465ca5f2ed1331188adb8feb024d6663b78f00f1f3f5346909946083b5",
];

/// **What a proof measured on the build the bench runs**: `now` on the one
/// of slot 484,841,302, `before` on the one before it. They pay the same
/// to the atom; they burn differently.
fn measured<T>(now: T, before: T) -> T {
    let (case, _, _) = case("sol-usdc");
    let runs = hex(&upgraded(&PROGRAM).unwrap_or(case.programs[&PROGRAM].sha256));
    match BUILDS.iter().position(|build| *build == runs) {
        Some(0) => now,
        Some(_) => before,
        None => panic!("{runs}: a build nothing was measured on"),
    }
}

/// Whether a transaction failed for its compute: the meter ran out in a
/// program's own code, or in what it asked of the runtime.
fn out_of_compute_units(why: &str) -> bool {
    why.contains("exceeded CUs meter") || why.contains("ComputationalBudgetExceeded")
}

/// The pairs of a case: the accounts the module calls a pool.
fn pools(case: &Case, bench: &Bench) -> Vec<Arc<dyn Pool>> {
    let info = MODULE.info();
    let found: Vec<Arc<dyn Pool>> = case
        .accounts
        .iter()
        .filter(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
        .map(|(key, _)| open(bench, key))
        .collect();
    assert!(!found.is_empty(), "a case with no pair");
    found
}

/// The one pair of the case named `name`, on a bench of its own.
fn case(name: &str) -> (Case, Bench, Arc<dyn Pool>) {
    let (found, case, bench) = recorded(&format!("{CASES}{name}")).remove(0);
    assert_eq!(found, format!("{CASES}{name}"));
    let pool = pools(&case, &bench).remove(0);
    (case, bench, pool)
}

fn open(bench: &Bench, key: &Address) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(*key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

fn mints(pool: &dyn Pool) -> [Address; 2] {
    let pair = pool.pair();
    [pair.base.mint, pair.quote.mint]
}

fn state(bench: &Bench, pair: &Address) -> LbPair {
    LbPair::decode(&bench.account(pair).unwrap().data).unwrap()
}

/// The first bytes of an event a program logs by calling itself
/// (`emit_cpi`), before the event's own discriminator.
const EVENT_TAG: [u8; 8] = [0xe4, 0x45, 0xa5, 0x2e, 0x51, 0xcb, 0x9a, 0x1d];
/// The discriminator of the second event of a swap, `Swap2Evt`, which
/// splits its fee.
const SWAP2_EVENT: [u8; 8] = [46, 116, 82, 215, 148, 27, 84, 77];

/// **What the program says a swap did**, from the two events it logs for
/// the one swap of a transaction, by calling itself: `Swap` (the pair, the
/// direction, what went in and what came out, the fee charged and the
/// protocol's part) and `Swap2Evt` (the fee split: the liquidity's, the
/// protocol's, the limit orders', a host's, and the token it is in).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Swapped {
    pair: Address,
    swap_for_y: bool,
    amount_in: u64,
    amount_out: u64,
    fee: u64,
    protocol_fee: u64,
    liquidity_fee: u64,
    orders_fee: u64,
    host_fee: u64,
    fee_on_input: bool,
    fee_in_x: bool,
}

fn swapped(ran: &Ran) -> Swapped {
    let events: Vec<&Vec<u8>> = ran
        .outcome
        .inner
        .iter()
        .filter(|(program, data)| *program == PROGRAM && data.starts_with(&EVENT_TAG))
        .map(|(_, data)| data)
        .collect();
    let one = |disc: &[u8; 8], len: usize| -> &Vec<u8> {
        let found: Vec<&&Vec<u8>> = events.iter().filter(|d| d[8..16] == *disc).collect();
        assert_eq!(found.len(), 1, "one event of each kind");
        assert_eq!(found[0].len(), len, "the event as this build logs it");
        found[0]
    };
    let swap = one(&program::SWAP_EVENT, 145);
    let split = one(&SWAP2_EVENT, 163);
    let word = |d: &[u8], at: usize| u64::from_le_bytes(d[at..at + 8].try_into().unwrap());
    // After the tag and the discriminator: the pair and the trader, the
    // first and the last bin; then each event's own fields.
    let pair = Address::new_from_array(swap[16..48].try_into().unwrap());
    assert_eq!(split[16..48], swap[16..48], "both events of one pair");
    Swapped {
        pair,
        amount_in: word(swap, 88),
        amount_out: word(swap, 96),
        swap_for_y: swap[104] != 0,
        fee: word(swap, 105),
        protocol_fee: word(swap, 113),
        liquidity_fee: word(split, 129),
        orders_fee: word(split, 145),
        host_fee: word(split, 153),
        fee_on_input: split[161] != 0,
        fee_in_x: split[162] != 0,
    }
}

/// **The fee a quote states is the fee the program charged**, for a swap
/// `ran` at that quote on `pool`, whose account was `was` before it.
///
/// The program says what it charged in its events: the fee, and its parts
/// (the liquidity's, the protocol's, the limit orders', a host's), which
/// add up to it; the quote's is that fee to the atom, in the token the
/// event says. The pair's account says the same of the protocol's part:
/// what it owes the protocol in that token moved by it, and in the other
/// token not at all. What the swap took and paid is what the trader gave
/// and received, where no mint withholds on a transfer.
fn the_fee_is_the_programs(
    what: &str,
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    was: &LbPair,
    quoted: &Quoted,
    ran: &Ran,
) -> Swapped {
    let event = swapped(ran);
    let pair = pool.pair();
    let swap_for_y = *input == pair.base.mint;
    assert_eq!(event.pair, pool.key(), "{what}: the event's pair");
    assert_eq!(
        event.swap_for_y, swap_for_y,
        "{what}: the event's direction"
    );
    assert_eq!(
        event.fee, quoted.fee_amount,
        "{what}: the fee the program says it charged against the quote's"
    );
    assert_eq!(
        event.liquidity_fee + event.protocol_fee + event.orders_fee + event.host_fee,
        event.fee,
        "{what}: the fee's parts"
    );
    assert_eq!(event.host_fee, 0, "{what}: no host is named");
    let fee_mint = if event.fee_in_x {
        pair.base.mint
    } else {
        pair.quote.mint
    };
    assert_eq!(quoted.fee_mint, fee_mint, "{what}: the fee's mint");
    assert_eq!(
        event.fee_on_input,
        fee_mint == *input,
        "{what}: the fee on the input"
    );
    let is = state(bench, &pool.key());
    let owed = |s: &LbPair| {
        if event.fee_in_x {
            (s.protocol_fee_x, s.protocol_fee_y)
        } else {
            (s.protocol_fee_y, s.protocol_fee_x)
        }
    };
    assert_eq!(
        owed(&is),
        (owed(was).0 + event.protocol_fee, owed(was).1),
        "{what}: what the pair owes the protocol"
    );
    let plain = |side: &dad_venue::Side| side.token_program != TOKEN_2022_PROGRAM;
    if plain(&pair.base) && plain(&pair.quote) {
        assert_eq!(
            moved(ran),
            (event.amount_in, event.amount_out),
            "{what}: the event's amounts"
        );
    }
    event
}

/// **A leg declares no less than its instruction burnt.** `Ok` is how far
/// over.
fn declared_over_burnt(ran: &Ran) -> Result<u64, String> {
    let (declared, burnt) = (u64::from(ran.leg.compute_units), ran.leg_units());
    if declared < burnt {
        return Err(format!(
            "the leg declares {declared} units and burnt {burnt}"
        ));
    }
    Ok(declared - burnt)
}

/// A request for the quote `quoted` of `amount` of `input` in `mode`,
/// with the turns the quote walked.
fn request_of(
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    mode: Mode,
    quoted: &Quoted,
) -> LegReq {
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    let mut req = request(bench, pool, input, amount_in, amount_out, mode);
    req.walk_steps = quoted.walk_steps;
    req
}

/// What a swap gave and received: what left the leg's source and what
/// reached its destination.
fn moved(ran: &Ran) -> (u64, u64) {
    (
        (-ran.outcome.token_delta(&ran.leg.source)) as u64,
        ran.outcome.token_delta(&ran.leg.destination) as u64,
    )
}

// --- states the chain does not show, written ------------------------------------

fn rewrite(bench: &mut Bench, key: &Address, change: impl FnOnce(&mut Vec<u8>)) {
    let mut account = bench
        .account(key)
        .unwrap_or_else(|| panic!("{key} is not on the bench"));
    change(&mut account.data);
    bench.svm.set_account(*key, account).unwrap();
}

/// Writes an account of `owner` with `data`, at the rent of its length.
fn write(bench: &mut Bench, key: &Address, owner: &Address, data: Vec<u8>) {
    let lamports = bench.svm.minimum_balance_for_rent_exemption(data.len());
    let account = Stored {
        lamports,
        data,
        owner: *owner,
        executable: false,
        rent_epoch: u64::MAX,
    };
    bench.svm.set_account(*key, account).unwrap();
}

fn remove(bench: &mut Bench, key: &Address) {
    bench.svm.set_account(*key, Stored::default()).unwrap();
    assert!(bench.account(key).is_none(), "{key}");
}

/// Both reserves of the pair hold half of what a token account can: a
/// written state does not run out of tokens before it runs out of bins.
fn fill_reserves(bench: &mut Bench, pair: &Address) {
    let s = state(bench, pair);
    for reserve in [s.reserve_x, s.reserve_y] {
        rewrite(bench, &reserve, |d| {
            d[64..72].copy_from_slice(&(u64::MAX / 2).to_le_bytes());
        });
    }
}

/// What a bin is written with.
#[derive(Debug, Clone, Copy)]
struct BinOf {
    x: u64,
    y: u64,
    price: u128,
    supply: u128,
    /// Limit orders not reached yet, and what is left of those a swap has
    /// started, in the token they sell; and whether they sell X.
    open: u64,
    processed: u64,
    ask: bool,
}

const PLAIN: BinOf = BinOf {
    x: 1_000_000_000,
    y: 1_000_000_000,
    price: 1 << 64,
    supply: 1 << 70,
    open: 0,
    processed: 0,
    ask: false,
};

fn array_key(pair: &Address, index: i32) -> Address {
    program::bin_array(pair, i64::from(index)).unwrap().0
}

/// **A bin array of `pair` written at its address**, every bin as `each`
/// says, the others empty.
fn write_array(bench: &mut Bench, pair: &Address, index: i32, each: impl Fn(i32) -> Option<BinOf>) {
    let mut d = vec![0u8; 10_136];
    d[..8].copy_from_slice(&program::account::BIN_ARRAY);
    d[8..16].copy_from_slice(&i64::from(index).to_le_bytes());
    d[16] = 2;
    d[24..56].copy_from_slice(pair.as_ref());
    for id in index * 70..index * 70 + 70 {
        let Some(b) = each(id) else { continue };
        let at = 56 + (id - index * 70) as usize * 144;
        d[at..at + 8].copy_from_slice(&b.x.to_le_bytes());
        d[at + 8..at + 16].copy_from_slice(&b.y.to_le_bytes());
        d[at + 16..at + 32].copy_from_slice(&b.price.to_le_bytes());
        d[at + 32..at + 48].copy_from_slice(&b.supply.to_le_bytes());
        d[at + 112..at + 120].copy_from_slice(&b.open.to_le_bytes());
        d[at + 120..at + 128].copy_from_slice(&(b.open + b.processed).to_le_bytes());
        d[at + 128..at + 136].copy_from_slice(&b.processed.to_le_bytes());
        d[at + 140] = u8::from(b.ask);
    }
    write(bench, &array_key(pair, index), &PROGRAM, d);
}

/// The pair's own bitmap, with these arrays set and no other.
fn bitmap_only(bench: &mut Bench, pair: &Address, indices: &[i32]) {
    rewrite(bench, pair, |d| {
        d[584..712].fill(0);
        for &i in indices {
            let place = (i + 512) as usize;
            d[584 + place / 64 * 8 + place % 64 / 8] |= 1 << (place % 8);
        }
    });
}

/// The pair's active bin, written.
fn active_at(bench: &mut Bench, pair: &Address, id: i32) {
    rewrite(bench, pair, |d| {
        d[76..80].copy_from_slice(&id.to_le_bytes())
    });
}

/// **A written market**: the recorded pair of `name`, its reserves full,
/// its active bin in the middle of array `index` (the one its price was
/// in), the arrays from `index − 2` to `index + 2` written with `bin` in
/// every bin, and set in its bitmap alone.
fn market(name: &str, bin: BinOf) -> (Case, Bench, Address, i32) {
    let (case, mut bench, pool) = case(name);
    let key = pool.key();
    let index = array_of(state(&bench, &key).active_id);
    fill_reserves(&mut bench, &key);
    active_at(&mut bench, &key, index * 70 + 35);
    let arrays: Vec<i32> = (index - 2..=index + 2).collect();
    for &i in &arrays {
        write_array(&mut bench, &key, i, |_| Some(bin));
    }
    bitmap_only(&mut bench, &key, &arrays);
    (case, bench, key, index)
}

// --- the recorded pairs -----------------------------------------------------------

/// **A case holds what its swaps read and name**, for each of the bench's
/// wallets and in each mode: every account the module asks for, each way
/// and as wide as a walk goes, and every account a leg names, was
/// recorded or was asked for at the slot and found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                let what = format!("{name}: {input}");
                let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
                read += reads.len();
                assert_eq!(unaccounted(&case, &fresh, reads), [], "{what}: read");
                for who in 0..WALLETS {
                    let bench = fresh.as_wallet(who);
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        for amount in LADDER {
                            let Ok(quoted) =
                                quote(&bench, &*pool, &input, amount, mode, Walk::WIDEST)
                            else {
                                continue;
                            };
                            let req = request_of(&bench, &*pool, &input, amount, mode, &quoted);
                            let leg = pool
                                .leg(&req, &bench.chain(), &bench.clock())
                                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                            let keys = names(&leg);
                            named += keys.len();
                            assert_eq!(unaccounted(&case, &fresh, keys), [], "{what}: named");
                        }
                    }
                }
            }
        }
    }
    println!("{read} addresses read, {named} named");
    assert_eq!((read, named), (217, 74_968), "read, named");
}

/// What one ladder of swaps did.
#[derive(Debug, Default, PartialEq, Eq)]
struct Ladder {
    /// Ran at the quote, and held to every point.
    ran: u32,
    /// Refused by the module.
    refused: u32,
    /// Declared past what a transaction has: run all the same where the
    /// program has the compute, and counted apart where it has not.
    past: u32,
    out_of_compute: u32,
    /// Walks of more than one turn, and the most turns of one.
    walked: u32,
    most_turns: u16,
}

/// **Runs the ladder in `mode` on every recorded pair, each way**, and
/// holds each swap the module quotes: paid to the atom, the fee the
/// program's, the limit the request's, no less declared than burnt.
fn ladder(mode: Mode) -> (Ladder, u64, f64) {
    let mut tally = Ladder::default();
    // How far over its burn a leg declares, at most: in units, and as a
    // share of the burn.
    let (mut over_most, mut over_share) = (0u64, 0f64);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for amount in LADDER {
                    let what = format!("{name}: {mode:?} {amount} of {input}");
                    let quoted = match quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST) {
                        Ok(quoted) => quoted,
                        Err(refusal) => {
                            assert!(
                                matches!(refusal, Refusal::NoDepth | Refusal::Inactive(_)),
                                "{what}: {refusal}"
                            );
                            tally.refused += 1;
                            continue;
                        }
                    };
                    let mut bench = fresh.clone();
                    let req = request_of(&bench, &*pool, &input, amount, mode, &quoted);
                    let (takes, pays) = (req.amount_in, req.amount_out);
                    let sent = swap(&mut bench, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    let within = sent.limit(&*pool, &req);
                    let ran = match (sent.ran(), within) {
                        (Ok(ran), _) => ran,
                        // Past what a transaction has, the program runs out
                        // of compute before its walk is done.
                        (Err(why), Err(declared)) => {
                            assert!(declared > COMPUTE_UNITS_MOST, "{what}: {declared}");
                            assert!(out_of_compute_units(&why), "{what}: {why}");
                            tally.out_of_compute += 1;
                            continue;
                        }
                        (Err(why), Ok(_)) => panic!("{what}: quoted {}: {why}", quoted.amount),
                    };
                    match within {
                        Ok(_) => holds(&bench, &case, &*pool, &req, &ran, (takes, pays))
                            .unwrap_or_else(|why| panic!("{what}: {why}")),
                        Err(declared) => {
                            assert!(declared > COMPUTE_UNITS_MOST, "{what}: {declared}");
                            moves_what_the_leg_says(
                                &bench,
                                &case,
                                &*pool,
                                &req,
                                &ran,
                                (takes, pays),
                            )
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                            tally.past += 1;
                        }
                    }
                    assert_eq!(moved(&ran), (takes, pays), "{what}: given, received");
                    assert_eq!(ran.leg.payer_rent, 0, "{what}: the venue charges no rent");
                    assert!(ran.leg.before.is_empty(), "{what}: nothing runs first");
                    the_fee_is_the_programs(
                        &what,
                        &bench,
                        &*pool,
                        &input,
                        &state(&fresh, &pool.key()),
                        &quoted,
                        &ran,
                    );
                    let over =
                        declared_over_burnt(&ran).unwrap_or_else(|why| panic!("{what}: {why}"));
                    over_most = over_most.max(over);
                    over_share = over_share.max(over as f64 / ran.leg_units() as f64);
                    // One atom more than the quote is not paid, and one
                    // less than it takes is not enough.
                    // Where the maximum does not buy the one atom asked, the
                    // program may say first that it bought nothing.
                    one_atom_short(&fresh, &*pool, &req, past_the_limit(mode))
                        .or_else(|why| match (mode, amount) {
                            (Mode::ExactOut, 1) => {
                                one_atom_short(&fresh, &*pool, &req, NOTHING_BOUGHT)
                            }
                            _ => Err(why),
                        })
                        .unwrap_or_else(|why| panic!("{what}: one atom short: {why}"));
                    if mode == Mode::ExactIn {
                        check::descriptor(
                            &MODULE,
                            &*pool,
                            &req,
                            &wallet(WALLETS - 1),
                            &fresh.chain(),
                            &fresh.clock(),
                        )
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    }
                    println!(
                        "{what}: {takes} for {pays}, fee {}, {} turns, leg declared {} and burnt {}",
                        quoted.fee_amount,
                        quoted.walk_steps.map_or("?".into(), |n| n.to_string()),
                        ran.leg.compute_units,
                        ran.leg_units()
                    );
                    let turns = quoted.walk_steps.expect("a walk says its turns");
                    tally.ran += 1;
                    tally.walked += u32::from(turns > 1);
                    tally.most_turns = tally.most_turns.max(turns);
                }
            }
        }
    }
    println!("{tally:?}; a leg declares at most {over_most} units and {over_share:.3} of its burn over it");
    (tally, over_most, over_share)
}

/// **A swap pays what the module quoted, to the atom**, each way on every
/// recorded pair, from an atom to more than the pair holds: across bins
/// of a step from one to 400, through arrays next to each other and far
/// apart, past the pair's bitmap into its extension, under a variable fee,
/// with limit orders, with the fee on the input and on token Y, across
/// mints that withhold on a transfer.
#[test]
fn an_exact_in_pays_what_the_module_quoted_to_the_atom() {
    let (tally, over_most, over_share) = ladder(Mode::ExactIn);
    assert_eq!(
        tally,
        measured(
            Ladder {
                ran: 145,
                refused: 122,
                past: 3,
                out_of_compute: 3,
                walked: 53,
                most_turns: 256,
            },
            Ladder {
                ran: 144,
                refused: 122,
                past: 2,
                out_of_compute: 4,
                walked: 52,
                most_turns: 231,
            }
        )
    );
    // What a leg declares is never under the burn (`ladder` holds it on
    // every swap), and over it by this much at most: in units, on a long
    // walk, and as a share of the burn. The turns are declared as the build
    // before burns them, which burns more at each.
    assert_eq!(over_most, measured(361_881, 147_119));
    assert!(over_share < measured(0.38, 0.25), "{over_share}");
}

/// **A swap that pins its output takes what the module quoted, to the
/// atom**, and pays exactly the output, each way on every recorded pair.
#[test]
fn an_exact_out_takes_what_the_module_quoted_to_the_atom() {
    let (tally, over_most, over_share) = ladder(Mode::ExactOut);
    assert_eq!(
        tally,
        Ladder {
            ran: 178,
            refused: 91,
            past: 1,
            out_of_compute: 1,
            walked: 54,
            most_turns: 195,
        }
    );
    assert_eq!(over_most, measured(349_894, 197_765));
    assert!(over_share < measured(0.32, 0.17), "{over_share}");
}

/// **What the module refuses, the program refuses**: an amount the module
/// says the pair cannot fill is sent all the same, and the program refuses
/// it with an error of its own: no array with liquidity left that way,
/// with the input pinned (asked for one atom of output) and with the
/// output pinned (allowed any input), where the pair's own bitmap names no
/// more and where its search would leave the bitmap for an extension the
/// pair does not have; an input too small to buy an atom.
///
/// Where the program gets that far. On the densest pairs the largest
/// amounts walk more bins than a transaction has compute for: the leg is
/// declared at the most there is, the program runs out before it reaches
/// the end of its arrays, and what it would have answered is not shown.
/// They are counted apart: the meter running out is no refusal of the
/// amount.
#[test]
fn what_the_module_refuses_the_program_refuses() {
    let (mut no_liquidity, mut no_extension, mut nothing, mut out_of_compute) = (0, 0, 0, 0);
    let mut past_the_arrays = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    for amount in LADDER {
                        let what = format!("{name}: {mode:?} {amount} of {input}");
                        match quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST) {
                            Ok(_) | Err(Refusal::Inactive(_)) => continue,
                            Err(Refusal::NoDepth) => {}
                            Err(other) => panic!("{what}: {other}"),
                        }
                        let mut bench = fresh.clone();
                        let req = match mode {
                            Mode::ExactIn => request(&bench, &*pool, &input, amount, 1, mode),
                            // Any input the trader has: the ceiling is
                            // not why it is refused.
                            Mode::ExactOut => {
                                request(&bench, &*pool, &input, u64::MAX / 4, amount, mode)
                            }
                        };
                        let sent = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                        let why = match sent.outcome {
                            Err(why) => why,
                            Ok(outcome) => panic!(
                                "{what}: the module refuses and the program paid {}",
                                outcome.token_delta(&sent.leg.destination)
                            ),
                        };
                        if is_the_venues(&why, &PROGRAM, NOTHING_BOUGHT) {
                            assert_eq!(mode, Mode::ExactIn, "{what}");
                            nothing += 1;
                        } else if is_the_venues(&why, &PROGRAM, NO_EXTENSION) {
                            // The search leaves the pair's bitmap for an
                            // extension the pair does not have.
                            no_extension += 1;
                        } else if is_the_venues(&why, &PROGRAM, NOT_ENOUGH_ACCOUNTS) {
                            // It walked every array the leg names, as many
                            // as a leg names at most from the active one on
                            // (one more where it names the one before), and
                            // asks for the next.
                            let arrays = sent.leg.swap.accounts.len() - arrays_named(&sent.leg);
                            let arrays = &sent.leg.swap.accounts[arrays..];
                            let active = array_of(state(&fresh, &pool.key()).active_id);
                            let active = array_key(&pool.key(), active);
                            let before = arrays.len() > ARRAYS_MOST || arrays[1].pubkey == active;
                            assert_eq!(arrays.len() - usize::from(before), ARRAYS_MOST, "{what}");
                            past_the_arrays += 1;
                        } else if is_an_error_of(&why, &PROGRAM) {
                            assert!(
                                is_the_venues(&why, &PROGRAM, NO_LIQUIDITY_LEFT),
                                "{what}: {why}"
                            );
                            no_liquidity += 1;
                        } else {
                            assert!(out_of_compute_units(&why), "{what}: {why}");
                            assert_eq!(sent.leg.compute_units, COMPUTE_UNITS_MOST, "{what}");
                            out_of_compute += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(
        (
            no_liquidity,
            no_extension,
            nothing,
            past_the_arrays,
            out_of_compute
        ),
        measured((64, 13, 32, 4, 64), (61, 11, 32, 0, 73)),
        "refused by both for no liquidity left, in the pair's bitmap and past it where the pair \
         has no extension, for nothing bought, and for an array past those a leg names; refused by the module where the program runs \
         out of compute first"
    );
}

/// One swap of `amount` of `input` in `mode` at its quote on `bench`, for
/// the request `edit` makes of it: run alone where `alone`, beside the
/// creation of its token accounts elsewhere, and held to every point, to
/// its fee and to its limit. `None` where the module has no quote.
#[allow(clippy::too_many_arguments)]
fn held_at_its_quote(
    what: &str,
    case: &Case,
    bench: &mut Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    mode: Mode,
    alone: bool,
    edit: impl FnOnce(&mut LegReq),
) -> Option<(LegReq, Quoted, Ran)> {
    let quoted = quote(bench, pool, input, amount, mode, Walk::WIDEST).ok()?;
    let mut req = request_of(bench, pool, input, amount, mode, &quoted);
    edit(&mut req);
    let was = state(bench, &pool.key());
    // At its quote, asked one atom more, it is refused: whatever slippage
    // the request itself carries.
    let at_quote = LegReq {
        slippage_bps: 0,
        ..req
    };
    one_atom_short(bench, pool, &at_quote, past_the_limit(mode))
        .unwrap_or_else(|why| panic!("{what}: one atom short: {why}"));
    let sent = if alone {
        swap_alone(bench, pool, &req)
    } else {
        swap(bench, pool, &req)
    };
    let ran = sent
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    holds(
        bench,
        case,
        pool,
        &req,
        &ran,
        (req.amount_in, req.amount_out),
    )
    .unwrap_or_else(|why| panic!("{what}: {why}"));
    declared_over_burnt(&ran).unwrap_or_else(|why| panic!("{what}: {why}"));
    assert_eq!(moved(&ran), (req.amount_in, req.amount_out), "{what}");
    the_fee_is_the_programs(what, bench, pool, input, &was, &quoted, &ran);
    Some((req, quoted, ran))
}

/// An amount each recorded pair quotes both ways: a thousandth of what it
/// holds of the input in its reserve, at least a thousand atoms.
fn modest(bench: &Bench, pool: &dyn Pool, input: &Address) -> u64 {
    let s = state(bench, &pool.key());
    let reserve = if *input == s.token_x_mint {
        s.reserve_x
    } else {
        s.reserve_y
    };
    let held = bench.account(&reserve).map_or(0, |account| {
        u64::from_le_bytes(account.data[64..72].try_into().unwrap())
    });
    (held / 1_000).max(1_000)
}

/// **A minimum of zero is the request's**: the program runs a swap whose
/// minimum is zero, each way on every pair, and the leg writes the zero
/// where the program reads it.
#[test]
fn the_program_runs_a_swap_at_a_minimum_of_zero() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                let what = format!("{name}: {input} at any price");
                let mut bench = fresh.clone();
                let amount = modest(&fresh, &*pool, &input);
                let Some((req, _, ran)) = held_at_its_quote(
                    &what,
                    &case,
                    &mut bench,
                    &*pool,
                    &input,
                    amount,
                    Mode::ExactIn,
                    false,
                    |req| req.slippage_bps = 10_000,
                ) else {
                    continue;
                };
                assert_eq!(req.min_out(), 0, "{what}");
                assert_eq!(ran.leg.swap.data[16..24], 0u64.to_le_bytes(), "{what}");
                ran_all += 1;
            }
        }
    }
    assert_eq!(ran_all, 28, "swaps run at a minimum of zero");
}

/// **A leg for another wallet pays that wallet**, each way on every pair
/// and in each mode: one of the bench's other wallets, whose token
/// accounts the cases account for. The trader's own account of the output
/// receives nothing.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut ran_all = 0;
    let another = wallet(WALLETS - 1);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let what = format!("{name}: {mode:?} of {input} for another wallet");
                    assert!(
                        MODULE.info().pays_another_wallet(&pool.pair(), &input),
                        "{what}: the venue pays any token account"
                    );
                    let mut bench = fresh.clone();
                    let out = pool.pair().other(&input).unwrap();
                    let trader = bench.trader;
                    let own = bench
                        .fund(&trader, &out.mint, &out.token_program, 77)
                        .unwrap();
                    let amount = modest(&fresh, &*pool, &input);
                    let Some((req, _, ran)) = held_at_its_quote(
                        &what,
                        &case,
                        &mut bench,
                        &*pool,
                        &input,
                        amount,
                        mode,
                        false,
                        |req| req.recipient = another,
                    ) else {
                        continue;
                    };
                    assert_eq!(
                        unaccounted(&case, &fresh, names(&ran.leg)),
                        [],
                        "{what}: named"
                    );
                    let paid = ran.outcome.tokens[&ran.leg.destination]
                        .1
                        .unwrap_or_else(|| panic!("{what}: the destination is no token account"));
                    assert_eq!(paid.owner, another, "{what}: whose account was paid");
                    assert_ne!(ran.leg.destination, own, "{what}");
                    assert_eq!(
                        bench
                            .account(&own)
                            .map(|account| account.data[64..72].to_vec()),
                        Some(77u64.to_le_bytes().to_vec()),
                        "{what}: the trader's own account of the output"
                    );
                    let _ = req;
                    ran_all += 1;
                }
            }
        }
    }
    assert_eq!(ran_all, 55, "swaps for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the amounts the trader's, who signs and is not written. The
/// venue charges nothing besides the swap.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let what = format!("{name}: {mode:?} of {input}, another wallet paying");
                    let mut bench = fresh.clone();
                    bench.payer = wallet(1);
                    let amount = modest(&fresh, &*pool, &input);
                    let Some((req, _, ran)) = held_at_its_quote(
                        &what,
                        &case,
                        &mut bench,
                        &*pool,
                        &input,
                        amount,
                        mode,
                        false,
                        |_| {},
                    ) else {
                        continue;
                    };
                    assert_ne!(req.payer, req.trader);
                    assert_eq!(ran.outcome.signers, [bench.payer, bench.trader], "{what}");
                    assert_eq!(ran.outcome.lamport_delta(&bench.trader), 0, "{what}");
                    assert_eq!((ran.leg.payer_rent, ran.leg.before.len()), (0, 0), "{what}");
                    let trader = ran
                        .leg
                        .swap
                        .accounts
                        .iter()
                        .find(|meta| meta.pubkey == bench.trader)
                        .unwrap();
                    assert!(trader.is_signer && !trader.is_writable, "{what}");
                    ran_all += 1;
                }
            }
        }
    }
    assert_eq!(ran_all, 55, "swaps another wallet paid for");
}

/// **The leg alone**: sent with nothing beside it, where its token
/// accounts are there already, the swap runs and pays the quote, each way
/// on every pair and in each mode. And the flags are the ones the program
/// needs: the same leg with any one of the accounts the swap writes named
/// read-only is refused, the pair, the extension where it is named, the
/// two reserves, the trader's two accounts, the oracle, the array before
/// the active one where the leg names it and the array the swap trades
/// in. An array it does not reach the program does not read:
/// named read-only, the swap runs.
#[test]
fn a_leg_sent_alone_runs_and_names_writable_what_the_program_writes() {
    let (mut ran_all, mut refused_read_only, mut arrays_not_reached) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let what = format!("{name}: {mode:?} of {input}, alone");
                    let mut bench = fresh.clone();
                    let amount = modest(&fresh, &*pool, &input);
                    let Some((req, _, ran)) = held_at_its_quote(
                        &what,
                        &case,
                        &mut bench,
                        &*pool,
                        &input,
                        amount,
                        mode,
                        true,
                        |_| {},
                    ) else {
                        continue;
                    };
                    assert_eq!(ran.created(), 0, "{what}");
                    ran_all += 1;
                    if mode == Mode::ExactOut {
                        continue;
                    }
                    // The arrays start after the program's own accounts:
                    // fifteen in the first form, sixteen in the second.
                    let first_array = if ran.leg.swap.data.len() == 24 {
                        15
                    } else {
                        16
                    };
                    // A leg may name first the array before the active one,
                    // which the program reads on its way to the active one.
                    let named = fresh
                        .account(&ran.leg.swap.accounts[first_array].pubkey)
                        .unwrap();
                    let named = BinArray::decode(&named.data).unwrap();
                    let pair = state(&fresh, &named.pair);
                    let active = i64::from(array_of(pair.active_id));
                    let preceding = if input == pair.token_x_mint {
                        named.index > active
                    } else {
                        named.index < active
                    };
                    for at in 0..ran.leg.swap.accounts.len() {
                        if !ran.leg.swap.accounts[at].is_writable {
                            continue;
                        }
                        let mut bench = fresh.clone();
                        let trader = bench.trader;
                        let side = pool.pair().side(&input).unwrap();
                        bench
                            .fund(&trader, &side.mint, &side.token_program, req.amount_in)
                            .unwrap();
                        let first = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                        bench.create_token_accounts(&first).unwrap();
                        let mut leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                        leg.swap.accounts[at].is_writable = false;
                        // The program's own accounts, the array before the
                        // active one where it is named and the first array
                        // every swap trades in are written by every swap;
                        // an array after it, by the swaps that walk that
                        // far.
                        let reached = at <= first_array + usize::from(preceding);
                        match bench.run_alone(&leg) {
                            Err(why) => {
                                assert!(
                                    is_the_venues(&why, &PROGRAM, NOT_WRITABLE),
                                    "{what}: account {at} read-only: {why}"
                                );
                                refused_read_only += 1;
                            }
                            Ok(_) => {
                                assert!(
                                    !reached,
                                    "{what}: account {at} read-only, and the program ran"
                                );
                                arrays_not_reached += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(
        (ran_all, refused_read_only, arrays_not_reached),
        (55, 246, 119),
        "legs run alone, refused with an account read-only, run with an array not reached read-only"
    );
}

/// **The leg's input is where it says**: another amount written at
/// `amount_in_at` is the amount traded, and the quote of that amount is
/// paid, each way on every pair.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_swapped() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                let base = modest(&fresh, &*pool, &input);
                for (built_for, written) in [(base, base / 3), (base / 4, base)] {
                    let what = format!("{name}: {written} of {input} written over {built_for}");
                    let (Ok(first), Ok(other)) = (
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
                        continue;
                    };
                    let mut bench = fresh.clone();
                    let mut req = request(&bench, &*pool, &input, built_for, 1, Mode::ExactIn);
                    // Declared from the turns of the larger walk.
                    req.walk_steps = first.walk_steps.max(other.walk_steps);
                    let ran = with_input(&mut bench, &*pool, &req, written)
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    holds(&bench, &case, &*pool, &req, &ran, (written, other.amount))
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    declared_over_burnt(&ran).unwrap_or_else(|why| panic!("{what}: {why}"));
                    assert_eq!(moved(&ran), (written, other.amount), "{what}");
                    the_fee_is_the_programs(
                        &what,
                        &bench,
                        &*pool,
                        &input,
                        &state(&fresh, &pool.key()),
                        &other,
                        &ran,
                    );
                    ran_all += 1;
                }
            }
        }
    }
    assert_eq!(ran_all, 56, "legs run with another input");
}

/// **The programs of the cases are of the builds the module says it was
/// proved against, and the module names no other than those the numbers
/// here were measured on**; and their images on
/// chain are as long as the module and `dad-tx` declare them.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    let mut images = 0;
    let mut cases_ran = std::collections::BTreeSet::new();
    for (name, case, _) in recorded(CASES) {
        let venue = case
            .programs
            .get(&info.program)
            .unwrap_or_else(|| panic!("{name}: the venue's program is not in the case"));
        cases_ran.insert((info.program, venue.sha256, venue.deployed_slot));
        for (program, build) in &case.programs {
            assert!(build.deployed_slot <= case.slot, "{name}: {program}");
        }
        assert!(
            info.proved.iter().any(|build| build.program == info.program
                && build.sha256 == venue.sha256
                && build.deployed_slot == venue.deployed_slot),
            "{name}: {} deployed at {} with SHA-256 {} is not in the module's `proved`",
            info.program,
            venue.deployed_slot,
            venue.sha256_hex()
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
    assert_eq!(images, 75, "images held to the chain's");
    // The proofs hold on each build the module names, the cases' own and the
    // other in its place ([`measured`]).
    let proved: Vec<String> = info.proved.iter().map(|b| hex(&b.sha256)).collect();
    assert_eq!(proved, BUILDS);
    assert_eq!(cases_ran.len(), 1);
}

/// The arrays a leg names: every account after the program's own.
fn arrays_named(leg: &dad_venue::Leg) -> usize {
    let own = if leg.swap.data.len() == 24 { 15 } else { 16 };
    leg.swap.accounts.len() - own
}

/// A leg built before a favourable move still lands. Move the market with
/// an actual opposite swap, not by changing the active id after the build.
#[test]
fn a_favourable_move_into_the_preceding_array_still_pays() {
    for down in [true, false] {
        let (_, mut fresh, pair, index) = market("sol-usdc", PLAIN);
        let state_before = state(&fresh, &pair);
        let (input, other, step) = if down {
            (state_before.token_x_mint, state_before.token_y_mint, 1)
        } else {
            (state_before.token_y_mint, state_before.token_x_mint, -1)
        };
        // The upward swap covers a jump over a hole as well.
        let preceding = index + step * if down { 1 } else { 2 };
        let cover = array_key(&pair, preceding);
        let edge = index * 70 + if down { 69 } else { 0 };
        active_at(&mut fresh, &pair, edge);
        bitmap_only(&mut fresh, &pair, &[index, preceding]);
        write_array(&mut fresh, &pair, index, |_| Some(PLAIN));
        let better = BinOf {
            price: if down {
                PLAIN.price * 101 / 100
            } else {
                PLAIN.price * 99 / 100
            },
            ..PLAIN
        };
        write_array(&mut fresh, &pair, preceding, |_| Some(better));
        let pool = open(&fresh, &pair);
        let trader = fresh.trader;
        for mint in [input, other] {
            let token_program = pool.pair().side(&mint).unwrap().token_program;
            fresh
                .fund(&trader, &mint, &token_program, 3_000_000_000)
                .unwrap();
        }
        let amount = 1_000_000;
        let reverse = 1_500_000_000;
        let q = quote(&fresh, &*pool, &other, reverse, Mode::ExactIn, Walk::WIDEST).unwrap();
        let req = request_of(&fresh, &*pool, &other, reverse, Mode::ExactIn, &q);
        let mover = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let q = quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST).unwrap();
            let req = request_of(&fresh, &*pool, &input, amount, mode, &q);
            let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let mut bench = fresh.clone();
            bench.run_alone(&mover).unwrap();
            assert_eq!(array_of(state(&bench, &pair).active_id), preceding);
            let moved_pool = open(&bench, &pair);
            let now = quote(&bench, &*moved_pool, &input, amount, mode, Walk::WIDEST).unwrap();
            match mode {
                Mode::ExactIn => assert!(now.amount > q.amount),
                Mode::ExactOut => assert!(now.amount < q.amount),
            }
            let landed = bench
                .clone()
                .run_alone(&leg)
                .unwrap_or_else(|why| panic!("{down} {mode:?}: {why}"));
            match mode {
                Mode::ExactIn => {
                    assert_eq!(landed.token_delta(&leg.source), -i128::from(amount));
                    assert_eq!(landed.token_delta(&leg.destination), i128::from(now.amount));
                }
                Mode::ExactOut => {
                    assert_eq!(landed.token_delta(&leg.source), -i128::from(now.amount));
                    assert_eq!(landed.token_delta(&leg.destination), i128::from(amount));
                }
            }

            // The very same leg without only that account gives DLMM 3005.
            let mut without = leg.clone();
            let first_array = leg.swap.accounts.len() - arrays_named(&leg);
            let meta = without.swap.accounts.remove(first_array);
            assert_eq!(meta.pubkey, cover);
            assert!(meta.is_writable && !meta.is_signer);
            let why = bench.run_alone(&without).unwrap_err();
            assert!(is_the_venues(&why, &PROGRAM, NOT_ENOUGH_ACCOUNTS), "{why}");

            // The extra account costs one key and one index in a v0
            // message that does not already name it (no address table).
            let size = |leg: &dad_venue::Leg| {
                let ix = std::slice::from_ref(&leg.swap);
                (
                    dad_tx::message::keys(&fresh.payer, ix),
                    dad_tx::wire::v0(&fresh.payer, ix, &[0; 32])
                        .unwrap()
                        .bytes()
                        .len(),
                )
            };
            let (keys, bytes) = size(&without);
            assert_eq!(size(&leg), (keys + 1, bytes + 33));

            // What the leg declares covers its swap at the state quoted,
            // where the program passes over that array, and after the move.
            let burnt = |outcome: &dad_conformance::bench::Outcome| outcome.units_of_last(1);
            let here = fresh.clone().run_alone(&leg).unwrap();
            let here_without = fresh.clone().run_alone(&without).unwrap();
            eprintln!(
                "{down} {mode:?}: declared {}, burnt {} quoted ({} without the array) and {} moved",
                leg.compute_units,
                burnt(&here),
                burnt(&here_without),
                burnt(&landed),
            );
            for outcome in [&here, &landed] {
                assert!(u64::from(leg.compute_units) >= burnt(outcome));
            }
        }
    }
}

/// **A quote walks the arrays the leg names and no more**: asked for one
/// array or two, a quote stops where the leg's instruction does, and the
/// same swap past them, sent with the leg of the narrower walk, is refused
/// by the program for the account it needs next; a quote within them is
/// paid. A request that lets a leg name no array has no leg.
#[test]
fn a_quote_walks_the_arrays_the_leg_names_and_no_more() {
    let (mut same, mut paid, mut refused) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    for amount in LADDER {
                        let wide = quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST);
                        for walk in [1u8, 2] {
                            let what = format!("{name}: {mode:?} {amount} of {input}, walk {walk}");
                            let narrow = quote(&fresh, &*pool, &input, amount, mode, Walk(walk));
                            match (&wide, &narrow) {
                                (Ok(wide), Ok(narrow)) => {
                                    assert_eq!(wide, narrow, "{what}");
                                    same += 1;
                                    // Within the arrays the leg names: paid.
                                    let mut req =
                                        request_of(&fresh, &*pool, &input, amount, mode, narrow);
                                    req.walk = Walk(walk);
                                    let mut bench = fresh.clone();
                                    let ran = swap(&mut bench, &*pool, &req)
                                        .unwrap_or_else(|d| panic!("{what}: {d}"))
                                        .ran()
                                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                                    assert!(arrays_named(&ran.leg) <= usize::from(walk), "{what}");
                                    assert_eq!(
                                        moved(&ran),
                                        (req.amount_in, req.amount_out),
                                        "{what}"
                                    );
                                    paid += 1;
                                }
                                (Ok(wide), Err(Refusal::NoDepth)) => {
                                    // Past the arrays the leg names: the
                                    // program asks for the next one.
                                    let mut req =
                                        request_of(&fresh, &*pool, &input, amount, mode, wide);
                                    req.walk = Walk(walk);
                                    let mut bench = fresh.clone();
                                    let sent = swap(&mut bench, &*pool, &req)
                                        .unwrap_or_else(|d| panic!("{what}: {d}"));
                                    assert_eq!(
                                        arrays_named(&sent.leg),
                                        usize::from(walk),
                                        "{what}"
                                    );
                                    match sent.outcome {
                                        Err(why) => assert!(
                                            is_the_venues(&why, &PROGRAM, NOT_ENOUGH_ACCOUNTS)
                                                || why.contains("exceeded CUs meter"),
                                            "{what}: {why}"
                                        ),
                                        Ok(_) => {
                                            panic!("{what}: the program ran past the arrays named")
                                        }
                                    }
                                    refused += 1;
                                }
                                (Err(a), Err(b)) => assert_eq!(a, b, "{what}"),
                                (Err(a), Ok(_)) => panic!("{what}: narrower and quoted, wider {a}"),
                                (Ok(_), Err(b)) => panic!("{what}: {b}"),
                            }
                        }
                    }
                }
            }
        }
    }
    // No array at all: no leg.
    let (_, fresh, pool) = case("sol-usdc");
    let input = pool.pair().quote.mint;
    let q = quote(&fresh, &*pool, &input, 1_000, Mode::ExactIn, Walk::WIDEST).unwrap();
    let mut req = request_of(&fresh, &*pool, &input, 1_000, Mode::ExactIn, &q);
    req.walk = Walk(0);
    assert!(matches!(
        pool.leg(&req, &fresh.chain(), &fresh.clock()),
        Err(dad_venue::Decline::Layout(_))
    ));
    assert_eq!(
        quote(&fresh, &*pool, &input, 1_000, Mode::ExactIn, Walk(0)),
        Err(Refusal::NoDepth)
    );
    assert_eq!(
        (same, paid, refused),
        (615, 615, 39),
        "the same quote, paid within, refused past"
    );
}

/// One swap sent on `bench` with a leg built on `built` (where the module
/// quotes it), and the program's answer.
fn sent_on(
    bench: &Bench,
    built: &Bench,
    key: &Address,
    input: &Address,
    amount: u64,
) -> Result<u64, String> {
    let pool = open(built, key);
    let q = quote(built, &*pool, input, amount, Mode::ExactIn, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"));
    let req = request_of(built, &*pool, input, amount, Mode::ExactIn, &q);
    let leg = pool.leg(&req, &built.chain(), &built.clock()).unwrap();
    let mut bench = bench.clone();
    let trader = bench.trader;
    let side = pool.pair().side(input).unwrap();
    bench.fund(&trader, &side.mint, &side.token_program, req.max_in())?;
    bench
        .run(&leg)
        .map(|outcome| outcome.token_delta(&leg.destination) as u64)
}

/// **A pair that does not trade is refused by both**, on states written
/// from recorded pairs: disabled, of either status the program reads as
/// disabled; of a kind that opens at a point, before it (by the slot and
/// by the time), and at it, where both trade; an opening point of a kind
/// the program does not know, on that kind of pair and on two that open at
/// no point, each way. And the one address a pair lets trade before
/// it opens, inside the time it says: the program runs its swap, and the
/// module has no quote for it, as for anyone (the page says so). Each
/// written pair's bytes say whether it trades: not where they are what
/// stops it (a status, a kind of point the program does not know), and
/// they do where the clock stops it.
#[test]
fn a_pair_that_does_not_trade_is_refused_by_both() {
    let mut refused = 0;
    // Disabled.
    let (_, fresh, pool) = case("sol-usdc");
    let key = pool.key();
    let input = pool.pair().quote.mint;
    for status in [1u8, 2, 255] {
        let mut bench = fresh.clone();
        rewrite(&mut bench, &key, |d| d[82] = status);
        assert_eq!(
            quote(
                &bench,
                &*open(&bench, &key),
                &input,
                1_000_000,
                Mode::ExactIn,
                Walk::WIDEST
            ),
            Err(Refusal::Inactive("the pair is disabled")),
            "{status}"
        );
        let why = sent_on(&bench, &fresh, &key, &input, 1_000_000).unwrap_err();
        assert!(is_the_venues(&why, &PROGRAM, DISABLED), "{status}: {why}");
        trades_by_its_bytes(
            &MODULE,
            &bench,
            &*open(&bench, &key),
            false,
            &format!("status {status}"),
        )
        .unwrap();
        refused += 1;
    }
    // An opening point of a kind the program does not know, on pairs of
    // kinds that open at no point: the program reads the kind on every
    // pair, and refuses it each way.
    for (name, kind) in [
        ("sol-usdc", PairType::Permissionless),
        ("token-2022", PairType::PermissionlessV2),
    ] {
        let (_, fresh, pool) = case(name);
        let key = pool.key();
        assert_eq!(state(&fresh, &key).pair_type, kind, "{name}");
        let mut bench = fresh.clone();
        rewrite(&mut bench, &key, |d| d[86] = 2);
        for input in mints(&*pool) {
            let what = format!("{name}, a point of kind 2: {input} in");
            let amount = modest(&fresh, &*pool, &input);
            assert_eq!(
                quote(
                    &bench,
                    &*open(&bench, &key),
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                Err(Refusal::Inactive(
                    "the pair opens at a point of a kind the program does not know"
                )),
                "{what}"
            );
            let why = sent_on(&bench, &fresh, &key, &input, amount).unwrap_err();
            assert!(
                is_the_venues(&why, &PROGRAM, NO_SUCH_ACTIVATION),
                "{what}: {why}"
            );
            refused += 1;
        }
        trades_by_its_bytes(&MODULE, &bench, &*open(&bench, &key), false, name).unwrap();
    }
    // A pair of a kind that opens at a point: the recorded one, of the
    // first such kind, written open from the clock less a second, and the
    // same written to open later.
    let (_, fresh, pool) = case("not-open");
    let key = pool.key();
    let input = pool.pair().quote.mint;
    assert_eq!(state(&fresh, &key).pair_type, PairType::Permission);
    let clock = fresh.clock();
    let mut open_bench = fresh;
    fill_reserves(&mut open_bench, &key);
    rewrite(&mut open_bench, &key, |d| {
        d[86] = 0;
        d[816..824].copy_from_slice(&clock.slot.to_le_bytes());
    });
    let paid = sent_on(&open_bench, &open_bench, &key, &input, 1_000_000).unwrap();
    assert!(paid > 0);
    for (activation_type, point, pre, swapper, runs) in [
        (0u8, clock.slot + 1, 0u64, false, false),
        (1, clock.unix_timestamp as u64 + 1, 0, false, false),
        (1, clock.unix_timestamp as u64, 0, false, true),
        (0, clock.slot, 0, false, true),
        (2, 0, 0, false, false),
        (1, clock.unix_timestamp as u64 + 10, 100, false, false),
        (1, clock.unix_timestamp as u64 + 10, 100, true, true),
        (1, clock.unix_timestamp as u64 + 200, 100, true, false),
    ] {
        let what = format!(
            "activation {activation_type} at {point}, {pre} before for the swapper {swapper}"
        );
        let mut bench = open_bench.clone();
        let trader = bench.trader;
        rewrite(&mut bench, &key, |d| {
            d[86] = activation_type;
            d[816..824].copy_from_slice(&point.to_le_bytes());
            d[824..832].copy_from_slice(&pre.to_le_bytes());
            if swapper {
                d[752..784].copy_from_slice(trader.as_ref());
            }
        });
        let quoted = quote(
            &bench,
            &*open(&bench, &key),
            &input,
            1_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        );
        let program = sent_on(&bench, &open_bench, &key, &input, 1_000_000);
        trades_by_its_bytes(
            &MODULE,
            &bench,
            &*open(&bench, &key),
            activation_type != 2,
            &what,
        )
        .unwrap();
        match (runs, swapper) {
            (true, false) => {
                assert_eq!(quoted.map(|q| q.amount), Ok(paid), "{what}");
                assert_eq!(program, Ok(paid), "{what}");
            }
            (true, true) => {
                // The program lets its own address in; the module has no
                // quote for anyone before the point.
                assert!(
                    matches!(quoted, Err(Refusal::Inactive(_))),
                    "{what}: {quoted:?}"
                );
                assert_eq!(program, Ok(paid), "{what}");
            }
            (false, _) => {
                let why = program.unwrap_err();
                if activation_type == 2 {
                    assert_eq!(
                        quoted,
                        Err(Refusal::Inactive(
                            "the pair opens at a point of a kind the program does not know"
                        )),
                        "{what}"
                    );
                    assert!(
                        is_the_venues(&why, &PROGRAM, NO_SUCH_ACTIVATION),
                        "{what}: {why}"
                    );
                } else {
                    assert!(
                        matches!(quoted, Err(Refusal::Inactive(_))),
                        "{what}: {quoted:?}"
                    );
                    assert!(is_the_venues(&why, &PROGRAM, DISABLED), "{what}: {why}");
                }
                refused += 1;
            }
        }
    }
    assert_eq!(refused, 12, "refused by both");
}

/// **What is at an array's address is taken as the program takes it**, on
/// the recorded SOL/USDC pair: no account where the bitmap says liquidity
/// is (absent, for the module; not the program's, for the program), an
/// array of another pair, one of another index, are refused by both. A
/// bitmap extension the caller does not hold is named by its address:
/// the leg names the program in its place, and the program runs the
/// swap while it stays in the pair's own bitmap. A pair priced past its
/// own bitmap needs it: without it the program refuses.
#[test]
fn what_is_at_an_arrays_address_is_taken_as_the_program_takes_it() {
    let (_, fresh, pool) = case("sol-usdc");
    let key = pool.key();
    let input = pool.pair().quote.mint;
    let first = array_key(&key, array_of(state(&fresh, &key).active_id));
    let mut refused = 0;
    for (what, change, code) in [
        ("no account", 0u8, NOT_THE_PROGRAMS),
        ("another pair's array", 1, ANOTHER_PAIRS_ARRAY),
        ("another index", 2, NOT_ENOUGH_ACCOUNTS),
    ] {
        let mut bench = fresh.clone();
        match change {
            0 => remove(&mut bench, &first),
            1 => rewrite(&mut bench, &first, |d| d[24..56].copy_from_slice(&[9; 32])),
            _ => rewrite(&mut bench, &first, |d| {
                let index = i64::from_le_bytes(d[8..16].try_into().unwrap());
                d[8..16].copy_from_slice(&(index + 1).to_le_bytes());
            }),
        }
        let quoted = quote(
            &bench,
            &*pool,
            &input,
            1_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        );
        assert!(
            matches!(
                quoted,
                Err(Refusal::Absent(_)) | Err(Refusal::Degenerate(_))
            ),
            "{what}: {quoted:?}"
        );
        let why = sent_on(&bench, &fresh, &key, &input, 1_000_000).unwrap_err();
        assert!(is_the_venues(&why, &PROGRAM, code), "{what}: {why}");
        refused += 1;
    }
    // The extension not held: the leg names the program in its place.
    let extension = program::bitmap_extension(&key).unwrap().0;
    assert!(
        fresh.account(&extension).is_some(),
        "the recorded pair has an extension"
    );
    let q = quote(
        &fresh,
        &*pool,
        &input,
        1_000_000,
        Mode::ExactIn,
        Walk::WIDEST,
    )
    .unwrap();
    let req = request_of(&fresh, &*pool, &input, 1_000_000, Mode::ExactIn, &q);
    let without = dad_conformance::bench::Without(fresh.chain(), extension);
    let leg = pool.leg(&req, &without, &fresh.clock()).unwrap();
    assert_eq!(leg.swap.accounts[1].pubkey, PROGRAM);
    assert!(!leg.swap.accounts[1].is_writable);
    let mut bench = fresh.clone();
    let trader = bench.trader;
    bench
        .fund(
            &trader,
            &input,
            &pool.pair().quote.token_program,
            req.max_in(),
        )
        .unwrap();
    let ran = bench.run(&leg).unwrap();
    assert_eq!(ran.token_delta(&leg.destination) as u64, q.amount);
    // Past its own bitmap a pair's walk needs the extension.
    let (_, fresh, pool) = case("extension");
    let key = pool.key();
    let extension = program::bitmap_extension(&key).unwrap().0;
    for input in mints(&*pool) {
        let without = dad_conformance::bench::Without(fresh.chain(), extension);
        let quoted = pool.quote(&dad_venue::Query {
            accounts: &without,
            clock: &fresh.clock(),
            input,
            amount: 1_000_000,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        });
        assert_eq!(quoted, Err(Refusal::NotHeld(extension)), "{input}");
        let q = quote(
            &fresh,
            &*pool,
            &input,
            1_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        let req = request_of(&fresh, &*pool, &input, 1_000_000, Mode::ExactIn, &q);
        let mut leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
        assert_eq!(leg.swap.accounts[1].pubkey, extension);
        leg.swap.accounts[1] = dad_venue::AccountMeta::new_readonly(PROGRAM, false);
        let mut bench = fresh.clone();
        let trader = bench.trader;
        let side = pool.pair().side(&input).unwrap();
        bench
            .fund(&trader, &side.mint, &side.token_program, req.max_in())
            .unwrap();
        let why = bench.run(&leg).unwrap_err();
        assert!(
            is_the_venues(&why, &PROGRAM, NO_EXTENSION),
            "{input}: {why}"
        );
        refused += 1;
    }
    assert_eq!(refused, 5, "refused by both");
}

/// **A pair is at the address its own account derives**, by its kind: a
/// pair of the first kind from its two mints and its step, or with its
/// factor of the fee too where its account says it was made so; one made
/// with a key of its creator's from that key, its mints and its step; one
/// of a launch from the launches' key and its mints; one of the second
/// generation from the preset of the fees it was made under and its
/// mints (no recorded pair is of a launch). Its arrays, its
/// bitmap extension and its oracle are where the module derives them, on
/// every recorded pair. A coin alone finds no pair: the other mint, the
/// step and the factor are part of its address.
#[test]
fn a_pair_is_at_the_address_its_account_derives() {
    use dad_venue_meteora_dlmm::accounts::PairType;
    let launches = Address::from_str_const("MFGQxwAmB91SwuYX36okv2Qmdc9aMuHTwWGUrp4AtB1");
    let (mut by_kind, mut arrays, mut extensions, mut oracles) = ([0u32; 4], 0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let d = fresh.account(&key).unwrap().data;
            let s = state(&fresh, &key);
            let (low, high) = if s.token_x_mint.as_ref() <= s.token_y_mint.as_ref() {
                (s.token_x_mint, s.token_y_mint)
            } else {
                (s.token_y_mint, s.token_x_mint)
            };
            let step_seed = &d[73..75];
            let factor_seed = &d[84..86];
            let bump = [d[72]];
            // A pair of the second generation is made under a preset of
            // the fees, an account of the program's by its index: found by
            // trying them.
            let preset = (s.pair_type == PairType::PermissionlessV2).then(|| {
                (0u16..2_048)
                    .find_map(|index| {
                        let (preset, _) = dad_token::pda::find(
                            &[b"preset_parameter2", &index.to_le_bytes()],
                            &PROGRAM,
                        )?;
                        (dad_token::pda::create(
                            &[preset.as_ref(), low.as_ref(), high.as_ref(), &bump],
                            &PROGRAM,
                        ) == Some(key))
                        .then_some(preset)
                    })
                    .unwrap_or_else(|| panic!("{name}: no preset of the fees derives the pair"))
            });
            let seeds: Vec<&[u8]> = match s.pair_type {
                PairType::Permission => {
                    vec![&d[784..816], low.as_ref(), high.as_ref(), step_seed, &bump]
                }
                PairType::CustomizablePermissionless => {
                    vec![launches.as_ref(), low.as_ref(), high.as_ref(), &bump]
                }
                PairType::PermissionlessV2 => vec![
                    preset.as_ref().unwrap().as_ref(),
                    low.as_ref(),
                    high.as_ref(),
                    &bump,
                ],
                _ if d[83] == 1 => vec![low.as_ref(), high.as_ref(), step_seed, factor_seed, &bump],
                _ => vec![low.as_ref(), high.as_ref(), step_seed, &bump],
            };
            assert_eq!(
                dad_token::pda::create(&seeds, &PROGRAM),
                Some(key),
                "{name}: the pair's own address"
            );
            assert_eq!(
                step_seed,
                s.bin_step.to_le_bytes(),
                "{name}: the step it was made with"
            );
            if d[83] == 1 && s.pair_type == PairType::Permissionless {
                assert_eq!(
                    program::pair(
                        &s.token_x_mint,
                        &s.token_y_mint,
                        s.bin_step,
                        u16::from_le_bytes([d[84], d[85]])
                    )
                    .map(|(k, _)| k),
                    Some(key),
                    "{name}"
                );
            }
            by_kind[s.pair_type as usize] += 1;
            // The coin alone: nothing.
            assert!(
                MODULE.derive(&s.token_x_mint).is_empty()
                    && MODULE.derive(&s.token_y_mint).is_empty()
            );
            // The oracle the pair names is where the program makes it.
            assert_eq!(
                program::oracle(&key).map(|(k, _)| k),
                Some(s.oracle),
                "{name}: the oracle"
            );
            oracles += 1;
            let extension = program::bitmap_extension(&key).unwrap().0;
            if let Some(account) = fresh.account(&extension) {
                assert_eq!(account.owner, PROGRAM);
                assert_eq!(
                    account.data[8..40],
                    key.to_bytes(),
                    "{name}: the extension names its pair"
                );
                extensions += 1;
            }
            for (k, account) in &case.accounts {
                if account.owner == PROGRAM
                    && account.data.starts_with(&program::account::BIN_ARRAY)
                {
                    let index = i64::from_le_bytes(account.data[8..16].try_into().unwrap());
                    assert_eq!(
                        program::bin_array(&key, index).map(|(a, _)| a),
                        Some(*k),
                        "{name}: array {index}"
                    );
                    assert_eq!(MODULE.pool_of(Role::Array, &account.data), Some(key));
                    arrays += 1;
                }
            }
        }
    }
    assert_eq!(
        (by_kind, arrays, extensions, oracles),
        ([4, 1, 0, 10], 136, 11, 15),
        "pairs by kind, arrays, extensions, oracles"
    );
}

/// The mint's bytes with an extension of `kind` and `value` added after
/// its others.
fn with_extension(mint: &[u8], kind: u16, value: &[u8]) -> Vec<u8> {
    let mut d = mint.to_vec();
    d.extend_from_slice(&kind.to_le_bytes());
    d.extend_from_slice(&(value.len() as u16).to_le_bytes());
    d.extend_from_slice(value);
    d
}

/// **A mint the module does not price is refused by both**, on the
/// recorded pair whose mint under Token-2022 carries extensions it does
/// not use, written paused, calling a program on transfer, and not
/// transferable: the module has no quote (the first does not trade, the
/// others it does not price) and the swap a leg built before the change
/// sends is refused, each way: by the token program for the first (67),
/// by the venue's for the hook whose accounts it is not given
/// (`MissingRemainingAccountForTransferHook`, 6077), and for the last by
/// the token program where the trader sends it (37) and by the venue's,
/// which does not take the reserve's account, where the pair does.
#[test]
fn a_mint_the_module_cannot_price_is_refused_by_both() {
    let (_, fresh, pool) = case("token-2022");
    let key = pool.key();
    let t22 = pool.pair().base.mint;
    assert_eq!(pool.pair().base.token_program, TOKEN_2022_PROGRAM);
    let mint = fresh.account(&t22).unwrap();
    let mut refused = 0;
    let mut hook = [0u8; 64];
    hook[32..].copy_from_slice(&[7; 32]);
    let mut paused = [0u8; 33];
    paused[32] = 1;
    for (what, kind, value) in [
        ("paused", 26u16, &paused[..]),
        ("a program on transfer", 14, &hook[..]),
        ("not transferable", 9, &[][..]),
    ] {
        let mut bench = fresh.clone();
        let data = with_extension(&mint.data, kind, value);
        write(&mut bench, &t22, &TOKEN_2022_PROGRAM, data);
        // The token program gives an account of a mint that does not
        // transfer an extension of its own when it is made: the pair's
        // reserve has it, as one made after the mint's would.
        if kind == 9 {
            let reserve = state(&bench, &key).reserve_x;
            let account = bench.account(&reserve).unwrap();
            let data = with_extension(&account.data, 13, &[]);
            write(&mut bench, &reserve, &TOKEN_2022_PROGRAM, data);
        }
        for input in mints(&*pool) {
            let quoted = quote(
                &bench,
                &*open(&bench, &key),
                &input,
                1_000_000,
                Mode::ExactIn,
                Walk::WIDEST,
            );
            match kind {
                26 => assert!(
                    matches!(quoted, Err(Refusal::Inactive(_))),
                    "{what}: {quoted:?}"
                ),
                _ => assert!(
                    matches!(quoted, Err(Refusal::Unsupported(_))),
                    "{what}: {quoted:?}"
                ),
            }
            let why = sent_on(&bench, &fresh, &key, &input, 1_000_000)
                .expect_err("the program ran a swap of a mint the module does not price");
            let refused_for_it = match kind {
                26 => is_the_venues(&why, &TOKEN_2022_PROGRAM, 67),
                // The venue's program does not take the reserve of a mint
                // that does not transfer, and the token program does not
                // take what the trader sends of it.
                9 => {
                    is_the_venues(&why, &TOKEN_2022_PROGRAM, 37)
                        || why.starts_with("InstructionError(3, InvalidAccountData)")
                }
                _ => is_the_venues(&why, &PROGRAM, 6_077),
            };
            assert!(refused_for_it, "{what}, {input} in: {why}");
            refused += 1;
        }
    }
    assert_eq!(refused, 6, "refused by both");
}

/// A schedule of a transfer fee: from its epoch, at most, in bps.
type Schedule = (u64, u64, u16);

/// The mint's two schedules, written: the older, then the newer.
fn write_schedules(bench: &mut Bench, mint: &Address, older: Schedule, newer: Schedule) {
    rewrite(bench, mint, |d| {
        let mut at = 166;
        while at + 4 <= d.len() {
            let kind = u16::from_le_bytes([d[at], d[at + 1]]);
            let len = usize::from(u16::from_le_bytes([d[at + 2], d[at + 3]]));
            if kind == 1 {
                // Two authorities and what is withheld: 72 bytes, then the
                // schedules of 18 bytes each.
                for (n, (epoch, most, bps)) in [older, newer].into_iter().enumerate() {
                    let s = at + 4 + 72 + 18 * n;
                    d[s..s + 8].copy_from_slice(&epoch.to_le_bytes());
                    d[s + 8..s + 16].copy_from_slice(&most.to_le_bytes());
                    d[s + 16..s + 18].copy_from_slice(&bps.to_le_bytes());
                }
                return;
            }
            at += 4 + len;
        }
        panic!("the mint has no transfer fee");
    });
}

/// **A mint's transfer fee is priced at the epoch in force**, on the
/// recorded pair whose mint withholds, with its two schedules written: the
/// newer from the next epoch, from this one and from the last, a fee
/// capped at a few atoms, at nothing, of all but a basis point, of the
/// whole up to a maximum. Each swap the module quotes, each way and in
/// each mode, is paid to the atom; an amount of which nothing would reach
/// the pair, or the trader, is refused by both.
#[test]
fn a_mints_transfer_fee_is_priced_at_the_epoch_in_force() {
    let (case, fresh, pool) = case("transfer-fee");
    let key = pool.key();
    let mint = pool.pair().base.mint;
    let epoch = fresh.clock().epoch;
    let (mut paid, mut refused) = (0, 0);
    for (older, newer) in [
        ((0, u64::MAX, 300), (epoch + 1, u64::MAX, 9_000)),
        ((0, u64::MAX, 9_000), (epoch, 5, 300)),
        ((0, 1_000, 50), (epoch - 1, 0, 0)),
        ((0, u64::MAX, 1), (epoch, u64::MAX, 9_999)),
        ((0, u64::MAX, 1), (epoch, 1_000_000, 10_000)),
    ] {
        let mut bench = fresh.clone();
        write_schedules(&mut bench, &mint, older, newer);
        for input in mints(&*pool) {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for amount in [1u64, 1_000, 1_000_000, 1_000_000_000] {
                    let what = format!("{older:?} {newer:?}: {mode:?} {amount} of {input}");
                    let opened = open(&bench, &key);
                    match quote(&bench, &*opened, &input, amount, mode, Walk::WIDEST) {
                        Ok(quoted) => {
                            let mut b = bench.clone();
                            let req = request_of(&b, &*opened, &input, amount, mode, &quoted);
                            let ran = swap(&mut b, &*opened, &req)
                                .unwrap_or_else(|d| panic!("{what}: {d}"))
                                .ran()
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            holds(
                                &b,
                                &case,
                                &*opened,
                                &req,
                                &ran,
                                (req.amount_in, req.amount_out),
                            )
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                            assert_eq!(moved(&ran), (req.amount_in, req.amount_out), "{what}");
                            the_fee_is_the_programs(
                                &what,
                                &b,
                                &*opened,
                                &input,
                                &state(&bench, &key),
                                &quoted,
                                &ran,
                            );
                            paid += 1;
                        }
                        Err(Refusal::NoDepth) => {
                            let mut b = bench.clone();
                            let req = match mode {
                                Mode::ExactIn => request(&b, &*opened, &input, amount, 1, mode),
                                Mode::ExactOut => {
                                    request(&b, &*opened, &input, u64::MAX / 4, amount, mode)
                                }
                            };
                            let sent = swap(&mut b, &*opened, &req)
                                .unwrap_or_else(|d| panic!("{what}: {d}"));
                            assert!(
                                sent.outcome.is_err(),
                                "{what}: the module refuses and the program ran"
                            );
                            refused += 1;
                        }
                        Err(other) => panic!("{what}: {other}"),
                    }
                }
            }
        }
    }
    assert_eq!((paid, refused), (63, 17), "paid, refused by both");
}

/// What the pair's fee was set to after a swap: its two references, its
/// accumulator and the time of its last swap.
fn fee_state(bench: &Bench, key: &Address) -> (u32, u32, i32, i64) {
    let f = state(bench, key).fee;
    (
        f.volatility_reference,
        f.volatility_accumulator,
        f.index_reference,
        f.last_update_timestamp,
    )
}

/// **The variable fee follows the program through a sequence**: on a
/// recorded pair, its accumulator written at its most and its last swap a
/// filter period ago, swaps one after the other, each way, with the clock moved on between them: inside the
/// filter period, at it and a second short of it, at the decay period and
/// a second short of it, and long past it. Each is quoted on the state
/// the one before left and paid to the atom, and what the program writes
/// of the references is what the clock says it met.
#[test]
fn the_variable_fee_follows_the_program_through_a_sequence() {
    let (case, fresh, pool) = case("volatile");
    let key = pool.key();
    let f = state(&fresh, &key).fee;
    assert!(f.variable_fee_control > 0);
    let (filter, decay) = (u32::from(f.filter_period), u32::from(f.decay_period));
    let mut bench = fresh;
    let last = bench.clock().unix_timestamp - i64::from(filter);
    rewrite(&mut bench, &key, |d| {
        d[40..44].copy_from_slice(&f.max_volatility_accumulator.to_le_bytes());
        d[56..64].copy_from_slice(&last.to_le_bytes());
    });
    let (mut ran_all, mut carried) = (0, 0);
    let [x, y] = mints(&*pool);
    for (wait, input, mode) in [
        (0, x, Mode::ExactIn),
        (1, y, Mode::ExactIn),
        (filter - 1, x, Mode::ExactOut),
        (filter, y, Mode::ExactIn),
        (1, x, Mode::ExactIn),
        (decay - 1, y, Mode::ExactOut),
        (decay, x, Mode::ExactIn),
        (decay * 10, y, Mode::ExactIn),
        (0, y, Mode::ExactIn),
        (2, x, Mode::ExactOut),
    ] {
        bench.advance(wait);
        let what = format!("after {wait} s: {mode:?} of {input}");
        let was = fee_state(&bench, &key);
        let opened = open(&bench, &key);
        // A swap of several bins where the pair has them, of one where not.
        let (amount, quoted) = [50u64, 5, 1]
            .iter()
            .find_map(|times| {
                let amount = modest(&bench, &*opened, &input) * times;
                quote(&bench, &*opened, &input, amount, mode, Walk::WIDEST)
                    .ok()
                    .map(|quoted| (amount, quoted))
            })
            .unwrap_or_else(|| panic!("{what}: no quote"));
        let req = request_of(&bench, &*opened, &input, amount, mode, &quoted);
        let s = state(&bench, &key);
        let ran = swap(&mut bench, &*opened, &req)
            .unwrap_or_else(|d| panic!("{what}: {d}"))
            .ran()
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        holds(
            &bench,
            &case,
            &*opened,
            &req,
            &ran,
            (req.amount_in, req.amount_out),
        )
        .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(moved(&ran), (req.amount_in, req.amount_out), "{what}");
        the_fee_is_the_programs(&what, &bench, &*opened, &input, &s, &quoted, &ran);
        // The references the program set: past the filter period from the
        // active bin and what the reduction keeps, nothing past the decay.
        let is = fee_state(&bench, &key);
        let elapsed = bench.clock().unix_timestamp - was.3;
        if elapsed >= i64::from(filter) {
            assert_eq!(is.2, s.active_id, "{what}: the index reference");
            let kept = if elapsed < i64::from(decay) {
                was.1 * u32::from(f.reduction_factor) / 10_000
            } else {
                0
            };
            assert_eq!(is.0, kept, "{what}: the volatility reference");
            carried += u32::from(kept > 0);
        } else {
            assert_eq!((is.0, is.2), (was.0, was.2), "{what}: the references stay");
        }
        // A swap that ends in the bin it began in leaves the pair's time.
        let stayed = state(&bench, &key).active_id == s.active_id;
        let time = if stayed {
            was.3
        } else {
            bench.clock().unix_timestamp
        };
        assert_eq!(is.3, time, "{what}: the time of the swap");
        ran_all += 1;
    }
    assert_eq!(ran_all, 10);
    assert!(carried > 0, "no swap carried a reference over");
}

/// **Limit orders are filled after a bin's liquidity, at its price and its
/// rate**, on a market written on the recorded SOL/USDC pair: every bin
/// with orders that sell Y (bid) and X (ask), on a pair that fills orders
/// and on one that does not, with the fee on the input and on token Y.
/// Each swap, each way and in each mode, from one bin into orders and past
/// them, is paid to the atom, with the fee the program says it charged.
#[test]
fn limit_orders_are_filled_after_a_bins_liquidity() {
    let mut ran_all = 0;
    for ask in [false, true] {
        for (function, collect) in [(2u8, 0u8), (2, 1), (1, 0), (0, 0)] {
            let (case, mut bench, key, _) = market(
                "sol-usdc",
                BinOf {
                    open: 400_000_000,
                    processed: 300_000_000,
                    ask,
                    ..PLAIN
                },
            );
            rewrite(&mut bench, &key, |d| {
                d[35] = function;
                d[36] = collect;
            });
            let pool = open(&bench, &key);
            for input in mints(&*pool) {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    for amount in [500_000_000u64, 1_200_000_000, 1_800_000_000, 9_000_000_000] {
                        let what = format!("ask {ask} function {function} fee mode {collect}: {mode:?} {amount} of {input}");
                        let quoted = quote(&bench, &*pool, &input, amount, mode, Walk::WIDEST)
                            .unwrap_or_else(|r| panic!("{what}: {r}"));
                        let mut b = bench.clone();
                        let req = request_of(&b, &*pool, &input, amount, mode, &quoted);
                        let ran = swap(&mut b, &*pool, &req)
                            .unwrap_or_else(|d| panic!("{what}: {d}"))
                            .ran()
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        holds(
                            &b,
                            &case,
                            &*pool,
                            &req,
                            &ran,
                            (req.amount_in, req.amount_out),
                        )
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                        assert_eq!(moved(&ran), (req.amount_in, req.amount_out), "{what}");
                        declared_over_burnt(&ran).unwrap_or_else(|why| panic!("{what}: {why}"));
                        let event = the_fee_is_the_programs(
                            &what,
                            &b,
                            &*pool,
                            &input,
                            &state(&bench, &key),
                            &quoted,
                            &ran,
                        );
                        // Orders filled carry a fee of their own share.
                        let _ = event.orders_fee;
                        ran_all += 1;
                    }
                }
            }
        }
    }
    assert_eq!(ran_all, 128);
}

/// The least amount of `input` an exact-in swap on `bench` walks `turns`
/// turns for, where there is one.
fn amount_for_turns(bench: &Bench, pool: &dyn Pool, input: &Address, turns: u16) -> Option<u64> {
    // Past the turns asked, or past the depth: too much. A quote of
    // nothing is too little.
    let much = |amount: u64| match quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST) {
        Ok(q) => q.walk_steps.unwrap() >= turns,
        Err(Refusal::NoDepth) => quote(
            bench,
            pool,
            input,
            amount / 2 + 1,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .is_ok(),
        Err(_) => true,
    };
    let (mut low, mut high) = (1u64, 1u64);
    while !much(high) {
        low = high;
        high = high.checked_mul(2)?;
    }
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if much(middle) {
            high = middle;
        } else {
            low = middle;
        }
    }
    quote(bench, pool, input, high, Mode::ExactIn, Walk::WIDEST)
        .ok()
        .filter(|q| q.walk_steps == Some(turns))
        .map(|_| high)
}

/// **A leg declares no less than its swap burns on the costliest bins
/// found**, written on two recorded pairs (one of two mints of the token
/// program, one with a mint under Token-2022): bins of a supply of one atom
/// and of 2¹²⁶, a variable fee, limit orders on either side and only
/// orders, the fee on token Y, a bin with nothing every other bin and
/// every fifth, arrays next to each other and 400 apart; each way, in each
/// mode, walks of one turn, of 31 and of 100 across arrays. Each is paid
/// to the atom, and the least the leg declares over the burn is pinned:
/// the parts are no less than what the program burns for them.
#[test]
fn a_leg_declares_no_less_than_the_costliest_bins_burn() {
    let (mut ran_all, mut least) = (0, u64::MAX);
    let orders = BinOf {
        open: 400_000_000,
        processed: 300_000_000,
        ..PLAIN
    };
    let grid: Vec<(&str, BinOf, u8, u8, u32)> = vec![
        ("plain", PLAIN, 0, 0, 0),
        ("a supply of an atom", BinOf { supply: 1, ..PLAIN }, 0, 0, 0),
        (
            "a supply of 2^126",
            BinOf {
                supply: 1 << 126,
                ..PLAIN
            },
            0,
            0,
            0,
        ),
        ("a variable fee", PLAIN, 0, 0, 1_000_000),
        ("bid orders", orders, 2, 0, 1_000_000),
        (
            "ask orders",
            BinOf {
                ask: true,
                ..orders
            },
            2,
            0,
            1_000_000,
        ),
        ("bid orders, the fee in Y", orders, 2, 1, 1_000_000),
        (
            "orders alone",
            BinOf {
                x: 0,
                y: 0,
                ..orders
            },
            2,
            1,
            1_000_000,
        ),
    ];
    for name in ["sol-usdc", "token-2022"] {
        for (what, bin, function, collect, control) in &grid {
            for (spread, every) in [
                ("next to each other", 1),
                ("every other bin", 2),
                ("every fifth bin", 5),
            ] {
                let (case, mut bench, key, index) = market(name, *bin);
                rewrite(&mut bench, &key, |d| {
                    d[16..20].copy_from_slice(&control.to_le_bytes());
                    d[20..24].copy_from_slice(&10_000_000u32.to_le_bytes());
                    d[35] = *function;
                    d[36] = *collect;
                });
                if every > 1 {
                    for i in index - 2..=index + 2 {
                        write_array(&mut bench, &key, i, |id| {
                            (id.rem_euclid(every) == 0).then_some(*bin)
                        });
                    }
                }
                let pool = open(&bench, &key);
                for input in mints(&*pool) {
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        for turns in [1u16, 31, 100] {
                            let label = format!(
                                "{name}, {what}, {spread}: {mode:?} of {input}, {turns} turns"
                            );
                            let Some(amount) = amount_for_turns(&bench, &*pool, &input, turns)
                            else {
                                continue;
                            };
                            let quoted =
                                quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                                    .unwrap();
                            let (amount, quoted) = match mode {
                                Mode::ExactIn => (amount, quoted),
                                Mode::ExactOut => {
                                    let out = quoted.amount;
                                    let Ok(q) =
                                        quote(&bench, &*pool, &input, out, mode, Walk::WIDEST)
                                    else {
                                        continue;
                                    };
                                    (out, q)
                                }
                            };
                            let mut b = bench.clone();
                            let req = request_of(&b, &*pool, &input, amount, mode, &quoted);
                            let ran = swap(&mut b, &*pool, &req)
                                .unwrap_or_else(|d| panic!("{label}: {d}"))
                                .ran()
                                .unwrap_or_else(|why| panic!("{label}: {why}"));
                            holds(
                                &b,
                                &case,
                                &*pool,
                                &req,
                                &ran,
                                (req.amount_in, req.amount_out),
                            )
                            .unwrap_or_else(|why| panic!("{label}: {why}"));
                            assert_eq!(moved(&ran), (req.amount_in, req.amount_out), "{label}");
                            let over = declared_over_burnt(&ran)
                                .unwrap_or_else(|why| panic!("{label}: {why}"));
                            least = least.min(over);
                            ran_all += 1;
                        }
                    }
                }
            }
        }
    }
    // The far arrays: the next one 400 away, each way.
    for (name, far) in [("sol-usdc", 400), ("sol-usdc", -400)] {
        let (case, mut bench, key, index) = market(name, PLAIN);
        let other = index + far;
        write_array(&mut bench, &key, other, |_| Some(PLAIN));
        bitmap_only(&mut bench, &key, &[index, other]);
        let pool = open(&bench, &key);
        let input = if far < 0 {
            pool.pair().base.mint
        } else {
            pool.pair().quote.mint
        };
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let label = format!("{name}, the next array {far} away: {mode:?}");
            let amount = amount_for_turns(&bench, &*pool, &input, 60).unwrap();
            let quoted =
                quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
            let (amount, quoted) = match mode {
                Mode::ExactIn => (amount, quoted),
                Mode::ExactOut => (
                    quoted.amount,
                    quote(&bench, &*pool, &input, quoted.amount, mode, Walk::WIDEST).unwrap(),
                ),
            };
            let mut b = bench.clone();
            let req = request_of(&b, &*pool, &input, amount, mode, &quoted);
            let ran = swap(&mut b, &*pool, &req)
                .unwrap()
                .ran()
                .unwrap_or_else(|why| panic!("{label}: {why}"));
            holds(
                &b,
                &case,
                &*pool,
                &req,
                &ran,
                (req.amount_in, req.amount_out),
            )
            .unwrap_or_else(|why| panic!("{label}: {why}"));
            let over = declared_over_burnt(&ran).unwrap_or_else(|why| panic!("{label}: {why}"));
            least = least.min(over);
            ran_all += 1;
        }
    }
    assert_eq!(
        (ran_all, least),
        (424, measured(2_496, 2_674)),
        "swaps run, the least a leg declared over its burn"
    );
}

/// **One swap, paid to the atom and declared no less than it burnt**: of
/// `amount` of `input` in `mode` on the pair `key` of `bench`, at its
/// quote: sent beside the creation of its token accounts, or, `alone`,
/// with nothing beside it, where they are there before it. The quote's
/// turns, what the leg declared and what the swap burnt.
#[allow(clippy::too_many_arguments)]
fn ran_at_its_quote(
    what: &str,
    case: &Case,
    bench: &Bench,
    key: &Address,
    input: &Address,
    amount: u64,
    mode: Mode,
    alone: bool,
) -> (Option<u16>, u64, u64) {
    let pool = open(bench, key);
    let quoted = quote(bench, &*pool, input, amount, mode, Walk::WIDEST)
        .unwrap_or_else(|r| panic!("{what}: {r}"));
    let mut b = bench.clone();
    let req = request_of(&b, &*pool, input, amount, mode, &quoted);
    let sent = if alone {
        swap_alone(&mut b, &*pool, &req)
    } else {
        swap(&mut b, &*pool, &req)
    };
    let ran = sent
        .unwrap_or_else(|d| panic!("{what}: {d}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    holds(
        &b,
        case,
        &*pool,
        &req,
        &ran,
        (req.amount_in, req.amount_out),
    )
    .unwrap_or_else(|why| panic!("{what}: {why}"));
    assert_eq!(moved(&ran), (req.amount_in, req.amount_out), "{what}");
    declared_over_burnt(&ran).unwrap_or_else(|why| panic!("{what}: {why}"));
    (
        quoted.walk_steps,
        u64::from(ran.leg.compute_units),
        ran.leg_units(),
    )
}

/// **A part holds what the program burns for it**: the same swap, of the
/// same amount and the same walk, on a state without what the part is for
/// (`without`) and on one with it (`with`), each paid to the atom and
/// declared no less than it burnt; what the leg declares more on `with` is
/// no less than what the program burnt more there. How far over, on the
/// part alone, and on the whole swap on `with`. Each sent as
/// [`ran_at_its_quote`] says of `alone`.
#[allow(clippy::too_many_arguments)]
fn part_holds(
    what: &str,
    case: &Case,
    without: &Bench,
    with: &Bench,
    key: &Address,
    input: &Address,
    amount: u64,
    mode: Mode,
    alone: bool,
) -> (u64, u64) {
    let (walked, declared, burnt) =
        ran_at_its_quote(what, case, without, key, input, amount, mode, alone);
    let (walked_with, declared_with, burnt_with) =
        ran_at_its_quote(what, case, with, key, input, amount, mode, alone);
    assert_eq!(walked, walked_with, "{what}: the same walk");
    let more = declared_with as i64 - declared as i64;
    let burnt_more = burnt_with as i64 - burnt as i64;
    assert!(
        more >= burnt_more,
        "{what}: the leg declares {more} more and the program burnt {burnt_more} more"
    );
    ((more - burnt_more) as u64, declared_with - burnt_with)
}

/// The rate a written reward emits at: 2⁸⁷ in the program's fixed point
/// of 64 bits, 2²³ atoms a second. With a million seconds since it was
/// last paid, the costliest found.
const REWARD_RATE: u128 = 1 << 87;
const REWARD_SINCE: u64 = 1_000_000;

/// **A reward of the pair, written in its slot `slot`**: a mint, a vault
/// and a funder, a duration of a day that ends past the clock, emitting
/// [`REWARD_RATE`] since `since` seconds before the clock (none: it
/// emitted nothing since it was paid).
fn write_reward(bench: &mut Bench, pair: &Address, slot: usize, since: u64) {
    let now = bench.clock().unix_timestamp as u64;
    rewrite(bench, pair, |d| {
        let at = 264 + 144 * slot;
        let n = slot as u8;
        d[at..at + 32].copy_from_slice(&[0x51 + n; 32]);
        d[at + 32..at + 64].copy_from_slice(&[0x61 + n; 32]);
        d[at + 64..at + 96].copy_from_slice(&[0x71 + n; 32]);
        d[at + 96..at + 104].copy_from_slice(&86_400u64.to_le_bytes());
        d[at + 104..at + 112].copy_from_slice(&(now + 50_000).to_le_bytes());
        d[at + 112..at + 128].copy_from_slice(&REWARD_RATE.to_le_bytes());
        d[at + 128..at + 136].copy_from_slice(&(now - since).to_le_bytes());
    });
}

/// **A pair that pays rewards is declared what the program pays them
/// over**: the first fifteen bins a swap trades in, and the arrays it
/// enters among them. On the recorded SOL/USDC pair and on markets written
/// on it (something to sell in every bin, and in every fifth, so that the
/// split crosses arrays), of each kind: one of neither (the recorded
/// one's), one of liquidity mining, one of limit orders. One reward and
/// two emitting at the costliest rate and time found, and two that
/// emitted nothing since they were paid; each way, in each mode, walks of
/// one turn, of eight, of fifteen and of thirty-one. Each swap is paid to
/// the atom with the rewards and without, by the same walk, and what the
/// leg declares more for them is no less than what the program burnt
/// more: the least over is pinned, on the rewards alone and on the whole
/// swap. A pair of limit orders pays none: its swaps declare and burn the
/// same either way. On the recorded pair of neither kind, whose bins hold
/// orders it fills only without rewards, the swap with them is held on
/// its own.
#[test]
fn a_pair_that_pays_rewards_is_declared_what_they_cost() {
    let (mut ran_all, mut least_part, mut least) = (0, u64::MAX, u64::MAX);
    for function in [0u8, 1, 2] {
        for (spread, every) in [("recorded", 0), ("every bin", 1), ("every fifth bin", 5)] {
            let (case, mut without, key) = if every == 0 {
                let (case, bench, pool) = case("sol-usdc");
                (case, bench, pool.key())
            } else {
                let (case, mut bench, key, index) = market("sol-usdc", PLAIN);
                if every > 1 {
                    for i in index - 2..=index + 2 {
                        write_array(&mut bench, &key, i, |id| {
                            (id.rem_euclid(every) == 0).then_some(PLAIN)
                        });
                    }
                }
                (case, bench, key)
            };
            rewrite(&mut without, &key, |d| d[35] = function);
            let pool = open(&without, &key);
            for (rewards, since) in [(1usize, REWARD_SINCE), (2, REWARD_SINCE), (2, 0)] {
                let mut with = without.clone();
                for slot in 0..rewards {
                    write_reward(&mut with, &key, slot, since);
                }
                for input in mints(&*pool) {
                    for turns in [1u16, 8, 15, 31] {
                        let Some(amount) = amount_for_turns(&without, &*pool, &input, turns) else {
                            continue;
                        };
                        for mode in [Mode::ExactIn, Mode::ExactOut] {
                            let what = format!(
                                "function {function}, {spread}, {rewards} rewards since \
                                 {since}: {mode:?} of {input}, {turns} turns"
                            );
                            let amount = match mode {
                                Mode::ExactIn => amount,
                                Mode::ExactOut => {
                                    quote(
                                        &without,
                                        &*pool,
                                        &input,
                                        amount,
                                        Mode::ExactIn,
                                        Walk::WIDEST,
                                    )
                                    .unwrap()
                                    .amount
                                }
                            };
                            // The recorded pair's bins have orders: a pair of neither
                            // kind fills them without the rewards and not with them,
                            // and the swap is held on its own.
                            if function == 0 && every == 0 {
                                let (_, declared, burnt) = ran_at_its_quote(
                                    &what, &case, &with, &key, &input, amount, mode, false,
                                );
                                least = least.min(declared - burnt);
                                ran_all += 1;
                                continue;
                            }
                            let (part, over) = part_holds(
                                &what, &case, &without, &with, &key, &input, amount, mode, false,
                            );
                            if function == 2 {
                                assert_eq!(part, 0, "{what}: a pair of limit orders pays none");
                            } else {
                                least_part = least_part.min(part);
                            }
                            least = least.min(over);
                            ran_all += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(
        (ran_all, least_part, least),
        measured((432, 421, 2_701), (432, 193, 2_710)),
        "swaps run with and without rewards, the least declared over the burn for them and \
         over the whole swap"
    );
}

/// **A pair that pays a reward fills its orders by its kind**, on markets
/// written on the recorded SOL/USDC pair with orders in every bin, selling
/// X and selling Y: a pair of limit orders fills them, one of liquidity
/// mining never does, and one of neither fills them only while it pays no
/// reward, with one reward or two. Each swap, each way and in each mode,
/// from one bin into the orders and past them, is paid to the atom, with
/// the fee the program says it charged.
#[test]
fn a_pair_that_pays_a_reward_fills_its_orders_by_its_kind() {
    let mut ran_all = 0;
    for ask in [false, true] {
        for function in [0u8, 1, 2] {
            for rewards in [0usize, 1, 2] {
                let (case, mut bench, key, _) = market(
                    "sol-usdc",
                    BinOf {
                        open: 400_000_000,
                        processed: 300_000_000,
                        ask,
                        ..PLAIN
                    },
                );
                rewrite(&mut bench, &key, |d| d[35] = function);
                for slot in 0..rewards {
                    write_reward(&mut bench, &key, slot, REWARD_SINCE);
                }
                let pool = open(&bench, &key);
                for input in mints(&*pool) {
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        for amount in [500_000_000u64, 1_800_000_000] {
                            let what = format!(
                                "ask {ask}, function {function}, {rewards} rewards: {mode:?} \
                                 {amount} of {input}"
                            );
                            let quoted = quote(&bench, &*pool, &input, amount, mode, Walk::WIDEST)
                                .unwrap_or_else(|r| panic!("{what}: {r}"));
                            let mut b = bench.clone();
                            let req = request_of(&b, &*pool, &input, amount, mode, &quoted);
                            let ran = swap(&mut b, &*pool, &req)
                                .unwrap_or_else(|d| panic!("{what}: {d}"))
                                .ran()
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            holds(
                                &b,
                                &case,
                                &*pool,
                                &req,
                                &ran,
                                (req.amount_in, req.amount_out),
                            )
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                            assert_eq!(moved(&ran), (req.amount_in, req.amount_out), "{what}");
                            the_fee_is_the_programs(
                                &what,
                                &b,
                                &*pool,
                                &input,
                                &state(&bench, &key),
                                &quoted,
                                &ran,
                            );
                            ran_all += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(ran_all, 144);
}

/// The extension of a token account under Token-2022 that requires a memo
/// before what it receives (`MemoTransfer`), and its length.
const MEMO_TRANSFER: u16 = 8;

/// **A destination that requires a memo is declared the memo the program
/// writes before it pays it**, on the pair with a mint under Token-2022:
/// the trader's account of that mint, there before the swap, written to
/// require a memo on what it receives. The program writes the memo and
/// pays the account; the same swap into the same account requiring none
/// is paid too, and what the leg declares more for the memo is no less
/// than what the program burnt more. In each mode, three amounts.
#[test]
fn a_destination_that_requires_a_memo_is_declared_the_memo() {
    let (case, fresh, pool) = case("token-2022");
    let key = pool.key();
    let (mint, input) = (pool.pair().base, pool.pair().quote.mint);
    assert_eq!(mint.token_program, TOKEN_2022_PROGRAM);
    let mut without = fresh;
    let trader = without.trader;
    let destination = without
        .fund(&trader, &mint.mint, &mint.token_program, 0)
        .unwrap();
    let mut with = without.clone();
    let mut account = with.account(&destination).unwrap();
    let mut data = account.data.clone();
    data.extend_from_slice(&MEMO_TRANSFER.to_le_bytes());
    data.extend_from_slice(&1u16.to_le_bytes());
    data.push(1);
    account.lamports = with.svm.minimum_balance_for_rent_exemption(data.len());
    account.data = data;
    with.svm.set_account(destination, account).unwrap();
    let (mut ran_all, mut least_part, mut least) = (0, u64::MAX, u64::MAX);
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        for amount in [10_000_000u64, 1_000_000_000, 20_000_000_000] {
            let amount = match mode {
                Mode::ExactIn => amount,
                Mode::ExactOut => {
                    quote(
                        &without,
                        &*pool,
                        &input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    )
                    .unwrap()
                    .amount
                }
            };
            let what = format!("{mode:?} of {amount}");
            let (part, over) = part_holds(
                &what, &case, &without, &with, &key, &input, amount, mode, true,
            );
            least_part = least_part.min(part);
            least = least.min(over);
            ran_all += 1;
        }
    }
    assert_eq!(
        (ran_all, least_part, least),
        measured((6, 148, 3_267), (6, 123, 4_161)),
        "swaps run into the account with and without a memo required, the least declared over \
         the burn for the memo and over the whole swap"
    );
}

/// **Every extension a mint under Token-2022 carries that a swap prices**,
/// by its number, with a value the token program reads as one of its kind:
/// all but the one that does not transfer and the transfer fee's. A close
/// authority, a confidential mint, a default state (initialized), an
/// interest rate, a permanent delegate, a hook calling no program, a
/// confidential fee, a metadata pointer and metadata, a group pointer and
/// a group, a member pointer and a member, a confidential supply, a scaled
/// amount of one, and a pause not set. Laid out the costliest way found:
/// the three a transfer looks for and finds (the delegate, the hook, the
/// pause) last, each lookup reading past all the others.
fn every_extension() -> Vec<(u16, Vec<u8>)> {
    let mut metadata = vec![7u8; 64];
    for (len, byte) in [(32u32, b'N'), (10, b'S'), (200, b'U')] {
        metadata.extend_from_slice(&len.to_le_bytes());
        metadata.extend(std::iter::repeat_n(byte, len as usize));
    }
    metadata.extend_from_slice(&0u32.to_le_bytes());
    let mut scaled = vec![0u8; 56];
    scaled[32..40].copy_from_slice(&1f64.to_le_bytes());
    scaled[48..56].copy_from_slice(&1f64.to_le_bytes());
    vec![
        (3, vec![5; 32]),
        (4, vec![0; 65]),
        (6, vec![1]),
        (10, vec![0; 52]),
        (16, vec![0; 129]),
        (18, vec![0; 64]),
        (19, metadata),
        (20, vec![0; 64]),
        (21, vec![0; 80]),
        (22, vec![0; 64]),
        (23, vec![0; 72]),
        (24, vec![0; 196]),
        (25, scaled),
        (12, vec![6; 32]),
        (14, vec![0; 64]),
        (26, vec![0; 33]),
    ]
}

/// A transfer fee's configuration that withholds nothing.
fn no_transfer_fee() -> (u16, Vec<u8>) {
    (1, vec![0; 108])
}

/// **The mint `mint` under Token-2022, carrying `extensions`** after its
/// 82 bytes, and the account type of a mint, where it carries any.
fn mint_carrying(bench: &mut Bench, mint: &Address, extensions: &[(u16, Vec<u8>)]) {
    let account = bench.account(mint).unwrap();
    let mut d = account.data[..82].to_vec();
    if !extensions.is_empty() {
        d.resize(165, 0);
        d.push(1);
        for (kind, value) in extensions {
            d = with_extension(&d, *kind, value);
        }
    }
    write(bench, mint, &TOKEN_2022_PROGRAM, d);
}

/// **Both mints of the recorded USDC/USDT pair under Token-2022**, with
/// no extension: the mints, the reserves and the pair's flags of the
/// token program its mints are under.
fn both_under_2022() -> (Case, Bench, Address) {
    let (case, mut bench, pool) = case("stable");
    let key = pool.key();
    let s = state(&bench, &key);
    for address in [s.token_x_mint, s.reserve_x, s.token_y_mint, s.reserve_y] {
        let account = bench.account(&address).unwrap();
        write(
            &mut bench,
            &address,
            &TOKEN_2022_PROGRAM,
            account.data.clone(),
        );
    }
    rewrite(&mut bench, &key, |d| {
        d[880] = 1;
        d[881] = 1;
    });
    (case, bench, key)
}

/// **Each extension of a mint is declared what the program and the token
/// program burn for it**, on the recorded USDC/USDT pair with both its
/// mints written under Token-2022, and on the recorded pair with a mint
/// under it. Each mint carries the last extension of the costliest order
/// found, and then every extension a swap prices in that order, sixteen,
/// and with them a transfer fee's configuration that withholds nothing,
/// last; on the recorded pair, its mint carries the ones it does not have
/// after its own. Each way, in each mode, a swap of one turn and one of
/// twenty: the same swap with the fewer extensions and the more is paid to
/// the atom, and what the leg declares more for them is no less than what
/// the programs burnt more. A pair whose mints carry no extension is held
/// on its own.
#[test]
fn each_extension_of_a_mint_is_declared_what_it_costs() {
    let (mut ran_all, mut least_part, mut least) = (0, u64::MAX, u64::MAX);
    let every = every_extension();
    let mut with_fee = every.clone();
    with_fee.push(no_transfer_fee());
    let (stable, none, key) = both_under_2022();
    let s = state(&none, &key);
    let mints = [s.token_x_mint, s.token_y_mint];
    let carrying = |extensions: &[(u16, Vec<u8>)]| {
        let mut bench = none.clone();
        for mint in &mints {
            mint_carrying(&mut bench, mint, extensions);
        }
        bench
    };
    let one = carrying(&every[every.len() - 1..]);
    let pairs = [
        ("sixteen on both", one.clone(), carrying(&every)),
        ("sixteen and a fee on both", one, carrying(&with_fee)),
    ];
    // What creating an account of each such mint burns over what `dad-tx`
    // declares for a creation under Token-2022 at one try, the heaviest
    // recorded mint's number: these mints carry more than any recorded
    // one, the margin pays the difference (its page), and each leg below
    // is sent with its accounts made before it.
    let declared = Creation::Made {
        bump: 255,
        token_program: TOKEN_2022_PROGRAM,
    }
    .units();
    let over: Vec<i64> = pairs
        .iter()
        .map(|(_, _, with)| {
            let burnt = made_for(with, &mints[0], &TOKEN_2022_PROGRAM).unwrap();
            i64::try_from(burnt).unwrap() - i64::from(declared)
        })
        .collect();
    // Another wallet paying, as the number is; 101 less where the owner
    // pays, as in a swap the trader pays for (1,549 on the first). At an
    // address that shares no byte with the start of the mint's or of the
    // payer's (`proof::made_for`), nine units less than at one that
    // shares one, as the number and the rows of `tests/token.rs` are
    // measured: 1,659 and 2,274 there, which the pages give.
    assert_eq!(
        over,
        [1_650, 2_265],
        "a creation of the sixteen, and of the sixteen and a fee, over its number"
    );
    let (recorded_case, recorded, pool) = case("token-2022");
    let mint = pool.pair().base.mint;
    let had: Vec<u16> = dad_token::mint::extensions(&recorded.account(&mint).unwrap().data)
        .unwrap()
        .map(|extension| extension.unwrap().0)
        .collect();
    let mut more = recorded.clone();
    let mut d = more.account(&mint).unwrap().data;
    for (kind, value) in every.iter().filter(|(kind, _)| !had.contains(kind)) {
        d = with_extension(&d, *kind, value);
    }
    write(&mut more, &mint, &TOKEN_2022_PROGRAM, d);
    for (what, without, with) in &pairs {
        held_both_ways(
            what,
            &stable,
            without,
            with,
            &key,
            &mut ran_all,
            &mut least_part,
            &mut least,
        );
    }
    held_both_ways(
        "the recorded mint and the rest",
        &recorded_case,
        &recorded,
        &more,
        &pool.key(),
        &mut ran_all,
        &mut least_part,
        &mut least,
    );
    // No extension at all.
    for input in mints {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let what = format!("no extension: {mode:?} of {input}");
            let (_, declared, burnt) =
                ran_at_its_quote(&what, &stable, &none, &key, &input, 1_000_000, mode, false);
            least = least.min(declared - burnt);
            ran_all += 1;
        }
    }
    assert_eq!(
        (ran_all, least_part, least),
        measured((28, 1_729, 5_286), (28, 1_162, 5_758)),
        "swaps run with fewer extensions and more, the least declared over the burn for them \
         and over the whole swap"
    );
}

/// [`part_holds`] for `without` and `with` of the pair `key`, each way and
/// in each mode, for a swap of one turn and one of twenty, and the least
/// over kept. Each leg is sent alone, its token accounts made before it:
/// a mint written with more extensions than any recorded one costs the
/// creation of its account more than `dad-tx` declares for it, which is
/// the heaviest recorded mint's number and no ceiling (its page; the
/// bench measures such mints in `tests/token.rs`), and the leg is what
/// is held here.
#[allow(clippy::too_many_arguments)]
fn held_both_ways(
    what: &str,
    case: &Case,
    without: &Bench,
    with: &Bench,
    key: &Address,
    ran_all: &mut u32,
    least_part: &mut u64,
    least: &mut u64,
) {
    let pool = open(without, key);
    for input in mints(&*pool) {
        for turns in [1u16, 20] {
            let Some(amount) = amount_for_turns(without, &*pool, &input, turns) else {
                continue;
            };
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let amount = match mode {
                    Mode::ExactIn => amount,
                    Mode::ExactOut => {
                        quote(without, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                            .unwrap()
                            .amount
                    }
                };
                let what = format!("{what}: {mode:?} of {input}, {turns} turns");
                let (part, over) =
                    part_holds(&what, case, without, with, key, &input, amount, mode, true);
                *least_part = (*least_part).min(part);
                *least = (*least).min(over);
                *ran_all += 1;
            }
        }
    }
}

/// **The pair's bitmap extension, written with the bits of `indices`
/// set** where the program sets them: over the pair, group `i / 512 − 1`,
/// bit `i % 512`; under it, with `k = −i − 1`, group `k / 512 − 1`, bit
/// `k % 512`.
fn write_extension(bench: &mut Bench, pair: &Address, indices: &[i32]) {
    let mut d = vec![0u8; 1_576];
    d[..8].copy_from_slice(&program::account::BITMAP_EXTENSION);
    d[8..40].copy_from_slice(pair.as_ref());
    for &i in indices {
        let (side, k) = if i > 0 {
            (40, i)
        } else {
            (40 + 12 * 64, -i - 1)
        };
        let (group, bit) = ((k / 512 - 1) as usize, (k % 512) as usize);
        let at = side + group * 64 + bit / 64 * 8;
        let mut word = u64::from_le_bytes(d[at..at + 8].try_into().unwrap());
        word |= 1 << (bit % 64);
        d[at..at + 8].copy_from_slice(&word.to_le_bytes());
    }
    let key = program::bitmap_extension(pair).unwrap().0;
    write(bench, &key, &PROGRAM, d);
}

/// **A jump written on the recorded USDC/USDT pair**, a step of one: its
/// reserves full, its active bin in the middle of array `start` and alone
/// there, every bin of array `to` written, and nothing else in its bitmap
/// or its extension.
fn jump(start: i32, to: i32) -> (Case, Bench, Address) {
    let (case, mut bench, pool) = case("stable");
    let key = pool.key();
    fill_reserves(&mut bench, &key);
    let active = start * 70 + 35;
    active_at(&mut bench, &key, active);
    write_array(&mut bench, &key, start, |id| {
        (id == active).then_some(PLAIN)
    });
    write_array(&mut bench, &key, to, |_| Some(PLAIN));
    let (inside, outside): (Vec<i32>, Vec<i32>) = [start, to]
        .into_iter()
        .partition(|i| (-512..=511).contains(i));
    bitmap_only(&mut bench, &key, &inside);
    write_extension(&mut bench, &key, &outside);
    (case, bench, key)
}

/// **A walk through the bitmap extension is declared what the program
/// reads of it**, on jumps written on the recorded USDC/USDT pair, a step
/// of one, whose bins reach the extension's last groups: a walk that
/// starts in an array the extension holds, and a search to the next
/// array that reads the extension, from the pair's bitmap and from the
/// extension, into it and out of it, to the next group and as far as the
/// pair's bins go (twelve groups each way), and across the whole bitmap
/// (twenty-four). Each is a swap of two turns, the active bin and the
/// next array's first, in each mode, paid to the atom, and held against
/// the same swap from array 0 to array 1 that reads no extension: what
/// the leg declares more is no less than what the program burnt more.
#[test]
fn a_walk_through_the_extension_is_declared_what_it_reads() {
    let (mut ran_all, mut least_part, mut least) = (0, u64::MAX, u64::MAX);
    for (start, to) in [
        (0, 512),
        (0, 1_024),
        (0, 6_238),
        (0, -513),
        (0, -1_025),
        (0, -6_239),
        (600, 0),
        (-600, 0),
        (600, 601),
        (-600, -601),
        (600, 6_238),
        (-600, -6_239),
        (6_200, 0),
        (-6_200, 0),
        (-6_200, 6_238),
        (6_200, -6_239),
        (-6_239, 6_238),
        (6_238, -6_239),
    ] {
        let up = to > start;
        let (case, with, key) = jump(start, to);
        let (_, without, _) = if up { jump(0, 1) } else { jump(0, -1) };
        let pool = open(&with, &key);
        let input = if up {
            pool.pair().quote.mint
        } else {
            pool.pair().base.mint
        };
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let what = format!("from array {start} to {to}: {mode:?}");
            let amount = match mode {
                Mode::ExactIn => amount_for_turns(&with, &*pool, &input, 2).unwrap(),
                Mode::ExactOut => 1_500_000_000,
            };
            let (part, over) = part_holds(
                &what, &case, &without, &with, &key, &input, amount, mode, false,
            );
            least_part = least_part.min(part);
            least = least.min(over);
            ran_all += 1;
        }
    }
    assert_eq!(
        (ran_all, least_part, least),
        measured((36, 228, 6_880), (36, 178, 4_964)),
        "swaps run through the extension, the least declared over the burn for what they read \
         of it and over the whole swap"
    );
}

/// **A swap goes no further than the pair's own last bin, each way**, on
/// markets written on the recorded USDC/USDT pair, a step of one, at the
/// ends of the bins it holds (436,704 each way): the active bin four bins
/// before the last, and every bin of its array written, past the last
/// too. A swap of five turns, to the last bin, is paid to the atom; one
/// that would go past it the module refuses and the program refuses
/// (`PairInsufficientLiquidity`), in each mode.
#[test]
fn a_swap_goes_no_further_than_the_pairs_last_bin() {
    let mut refused = 0;
    for up in [true, false] {
        let (case, mut bench, pool) = case("stable");
        let key = pool.key();
        let s = state(&bench, &key);
        let last = if up { s.max_bin_id } else { s.min_bin_id };
        assert_eq!(last.abs(), 436_704);
        let index = array_of(last);
        fill_reserves(&mut bench, &key);
        active_at(&mut bench, &key, if up { last - 4 } else { last + 4 });
        write_array(&mut bench, &key, index, |_| Some(PLAIN));
        bitmap_only(&mut bench, &key, &[]);
        write_extension(&mut bench, &key, &[index]);
        let pool = open(&bench, &key);
        let input = if up {
            pool.pair().quote.mint
        } else {
            pool.pair().base.mint
        };
        let five = amount_for_turns(&bench, &*pool, &input, 5).unwrap();
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let what = format!("up {up}: {mode:?}");
            let amount = match mode {
                Mode::ExactIn => five,
                Mode::ExactOut => {
                    quote(&bench, &*pool, &input, five, Mode::ExactIn, Walk::WIDEST)
                        .unwrap()
                        .amount
                }
            };
            ran_at_its_quote(&what, &case, &bench, &key, &input, amount, mode, false);
            // Six bins' worth: the five to the last hold five.
            let past = 6 * PLAIN.x;
            assert_eq!(
                quote(&bench, &*pool, &input, past, mode, Walk::WIDEST),
                Err(Refusal::NoDepth),
                "{what}"
            );
            let mut b = bench.clone();
            let req = match mode {
                Mode::ExactIn => request(&b, &*pool, &input, past, 1, mode),
                Mode::ExactOut => request(&b, &*pool, &input, u64::MAX / 4, past, mode),
            };
            let sent = swap(&mut b, &*pool, &req).unwrap_or_else(|d| panic!("{what}: {d}"));
            let why = sent.outcome.unwrap_err();
            assert!(
                is_the_venues(&why, &PROGRAM, PAST_THE_LAST_BIN),
                "{what}: {why}"
            );
            refused += 1;
        }
    }
    assert_eq!(refused, 4, "refused by both");
}

/// What `amount` of `input` is worth at the pair's spot rate, in `mode`.
fn at_spot(
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Result<u64, Refusal> {
    pool.at_spot(&dad_venue::Query {
        accounts: &bench.chain(),
        clock: &bench.clock(),
        input: *input,
        amount,
        mode,
        walk: Walk::WIDEST,
    })
}

/// **A swap in the first bin is paid the spot answer by the program**, on
/// every recorded pair, each way: the largest power of ten whose quote
/// trades in one bin and is paid something is paid that quote, which is
/// under the answer by no more than what an atom is worth and an atom
/// (the fee and the output each rounded once); the same swap asked for an
/// atom more than the answer is refused by the program. So the answer is
/// the price of the bin the next atom trades in, at the rate the program
/// charges there.
#[test]
fn a_swap_in_the_first_bin_is_paid_the_spot_answer_by_the_program() {
    let (mut paid_all, mut nearest_ppm) = (0, 0u64);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                let Some((amount, quoted)) = (0..19u32).rev().find_map(|k| {
                    let amount = 10u64.pow(k);
                    quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                        .ok()
                        .filter(|q| q.walk_steps == Some(1) && q.amount > 0)
                        .map(|q| (amount, q))
                }) else {
                    continue;
                };
                let what = format!("{name}: {amount} of {input}");
                let worth = at_spot(&fresh, &*pool, &input, amount, Mode::ExactIn).unwrap();
                let atom = at_spot(&fresh, &*pool, &input, 1, Mode::ExactIn).unwrap();
                assert!(
                    quoted.amount <= worth,
                    "{what}: {} over {worth}",
                    quoted.amount
                );
                assert!(
                    worth - quoted.amount <= atom + 1,
                    "{what}: {} under {worth}",
                    quoted.amount
                );
                let mut bench = fresh.clone();
                let req = request_of(&bench, &*pool, &input, amount, Mode::ExactIn, &quoted);
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap()
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(moved(&ran), (amount, quoted.amount), "{what}");
                // Asked for an atom more than the answer: refused.
                let more = LegReq {
                    amount_out: worth + 1,
                    ..req
                };
                let leg = pool.leg(&more, &fresh.chain(), &fresh.clock()).unwrap();
                dad_conformance::proof::venue_refuses(&fresh, &*pool, &more, &leg, TOO_LITTLE_PAID)
                    .unwrap_or_else(|why| panic!("{what}: an atom over the answer: {why}"));
                nearest_ppm = nearest_ppm.max((worth - quoted.amount) * 1_000_000 / worth);
                paid_all += 1;
            }
        }
    }
    assert_eq!(paid_all, 27, "swaps in the first bin paid the answer");
    println!("furthest under the answer: {nearest_ppm} ppm");
}

/// **A fee that falls along the walk lets a larger swap beat the spot
/// answer, and never the answer at the base rate.** Written on the
/// recorded SOL/USDC pair: bins of a step of 4 at prices that rise by it,
/// the index reference 30 bins over the active one inside the filter
/// period, a variable fee controlled at 10⁶: a purchase of X walks toward
/// the reference and is charged less at every bin, by more than the price
/// rises. A swap of one bin is under the answer; one of forty bins is
/// paid more than its amount at the first bin's rate, and less than its
/// amount at the first bin's price under the base rate alone, which is the
/// bound the page states.
#[test]
fn a_fee_that_falls_along_the_walk_is_bounded_by_the_base_rate() {
    let (case, mut bench, key, index) = market("sol-usdc", PLAIN);
    let active = index * 70 + 35;
    let price = |id: i32| ((1u128 << 64) as f64 * 1.0004f64.powi(id - active)) as u128;
    for i in index - 2..=index + 2 {
        write_array(&mut bench, &key, i, |id| {
            Some(BinOf {
                price: price(id),
                ..PLAIN
            })
        });
    }
    let now = bench.clock().unix_timestamp;
    rewrite(&mut bench, &key, |d| {
        d[16..20].copy_from_slice(&1_000_000u32.to_le_bytes());
        d[20..24].copy_from_slice(&10_000_000u32.to_le_bytes());
        d[44..48].copy_from_slice(&0u32.to_le_bytes());
        d[48..52].copy_from_slice(&(active + 30).to_le_bytes());
        d[56..64].copy_from_slice(&now.to_le_bytes());
    });
    let pool = open(&bench, &key);
    let input = pool.pair().quote.mint;
    let s = state(&bench, &key);
    let fees =
        dad_venue_meteora_dlmm::price::Fees::at(&s.fee, s.bin_step, s.active_id, now).unwrap();
    let (first, next) = (fees.rate(active).unwrap(), fees.rate(active + 1).unwrap());
    assert!(first > next, "the fee falls toward the reference");
    let base = u128::from(s.fee.base_factor) * u128::from(s.bin_step) * 10;
    let mut beaten = 0;
    for turns in [1u16, 40] {
        let amount = amount_for_turns(&bench, &*pool, &input, turns).unwrap();
        let quoted = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
        let worth = at_spot(&bench, &*pool, &input, amount, Mode::ExactIn).unwrap();
        let bound =
            dad_venue_meteora_dlmm::price::at_price(amount, price(active), base, false, true)
                .unwrap();
        let mut b = bench.clone();
        let req = request_of(&b, &*pool, &input, amount, Mode::ExactIn, &quoted);
        let ran = swap(&mut b, &*pool, &req).unwrap().ran().unwrap();
        holds(&b, &case, &*pool, &req, &ran, (amount, quoted.amount)).unwrap();
        assert_eq!(moved(&ran), (amount, quoted.amount));
        assert!(
            quoted.amount < bound,
            "{turns}: {} not under {bound}",
            quoted.amount
        );
        if turns == 1 {
            assert!(
                quoted.amount <= worth,
                "one bin: {} over {worth}",
                quoted.amount
            );
        } else {
            assert!(
                quoted.amount > worth,
                "forty bins: {} not over {worth}",
                quoted.amount
            );
            beaten += 1;
        }
        println!(
            "{turns} turns: paid {}, answer {worth}, bound {bound}",
            quoted.amount
        );
    }
    assert_eq!(beaten, 1);
}
