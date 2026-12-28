//! **What every proof does**: find the recorded cases, ask a pool for a
//! quote, build its leg for the bench's trader, run it, and hold what the
//! transaction did to what the module said.

use std::collections::BTreeMap;
use std::path::PathBuf;

use dad_token::address::TOKEN_2022_PROGRAM;
use dad_tx::budget::{self, Creation, LegUnits};
use dad_venue::{
    check, Decline, Info, Kind, Leg, LegReq, Mode, Pool, Query, Quoted, Refusal, Role,
    TokenAccount, Venue, Walk,
};
use solana_address::Address;

use crate::bench::{trader_is_safe, Bench, Outcome, COMPUTE_BUDGET_INSTRUCTION_UNITS};
use crate::case::{cases, Case};

/// Where the cases are: `DAD_CONFORMANCE_CASES`, or `cases/` next to this
/// crate.
pub fn cases_dir() -> PathBuf {
    std::env::var_os("DAD_CONFORMANCE_CASES").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("cases"),
        PathBuf::from,
    )
}

/// Where the programs' executables are: `DAD_CONFORMANCE_PROGRAMS`, or
/// `programs/` next to this crate.
pub fn programs_dir() -> PathBuf {
    std::env::var_os("DAD_CONFORMANCE_PROGRAMS").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("programs"),
        PathBuf::from,
    )
}

/// **The cases whose name starts with `prefix`, each on a bench.** A proof
/// without its cases or without their programs proves nothing: it stops
/// here, and says what is missing.
pub fn recorded(prefix: &str) -> Vec<(String, Case, Bench)> {
    each_recorded(prefix).collect()
}

/// **[`recorded`], one case at a time**: the cases are found and read
/// first, and each case's bench is made when the walk reaches the case
/// and dropped when it leaves it. A bench holds the runtime and every
/// program of its case, some 15 MB in a debug build: a proof that walks
/// every case holds one, and not one for each case.
pub fn each_recorded(prefix: &str) -> impl Iterator<Item = (String, Case, Bench)> {
    each_of(cases_dir(), prefix)
}

/// **The cases of a sealed folder beside `cases/`**, each on a bench:
/// `folder` of this crate, held first to the seals of its `evidence`.
/// They run beside the historical cases, never in their place.
pub fn sealed(folder: &str, evidence: &str, prefix: &str) -> Vec<(String, Case, Bench)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(folder);
    crate::fetch::verify_inventory(&dir, evidence).unwrap_or_else(|why| panic!("{why}"));
    each_of(dir, prefix).collect()
}

fn each_of(dir: PathBuf, prefix: &str) -> impl Iterator<Item = (String, Case, Bench)> {
    let found = cases(&dir, prefix).unwrap_or_else(|why| panic!("{why}"));
    assert!(
        !found.is_empty(),
        "no case named `{prefix}…` in {}",
        dir.display()
    );
    let programs = programs_dir();
    found.into_iter().map(move |(name, case)| {
        let bench = Bench::new(&case, &programs).unwrap_or_else(|why| panic!("{name}: {why}"));
        (name, case, bench)
    })
}

/// **The addresses among `named` that a case does not account for**: not
/// on the bench made from it (what the case recorded, its programs, the
/// runtime's own accounts, the trader), and not asked for at the slot and
/// found absent. A case that accounts for all a swap reads and names is
/// the chain as that swap saw it; one that does not would have the module
/// told "absent" of an account nobody asked the chain about.
pub fn unaccounted(
    case: &Case,
    fresh: &Bench,
    named: impl IntoIterator<Item = Address>,
) -> Vec<Address> {
    named
        .into_iter()
        .filter(|key| fresh.account(key).is_none() && !case.absent.contains(key))
        .collect()
}

/// Every address a leg names: its instructions' programs and accounts,
/// and the token accounts it needs with their mints and programs.
pub fn names(leg: &Leg) -> Vec<Address> {
    let mut keys = Vec::new();
    for ix in leg.before.iter().chain([&leg.swap]) {
        keys.push(ix.program_id);
        keys.extend(ix.accounts.iter().map(|meta| meta.pubkey));
    }
    for account in &leg.token_accounts {
        keys.extend([account.address, account.mint, account.token_program]);
    }
    keys
}

/// What `pool` answers for `amount` of `input`, on the bench's chain and
/// at its clock.
pub fn quote(
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    mode: Mode,
    walk: Walk,
) -> Result<Quoted, Refusal> {
    pool.quote(&Query {
        accounts: &bench.chain(),
        clock: &bench.clock(),
        input: *input,
        amount,
        mode,
        walk,
    })
}

/// **Whether `pool` trades by its own account's bytes on `bench`, as
/// `venue` reads them** ([`Venue::trading`]), against `trades`; and the
/// rest of what those bytes say, held to the pool (`check::bytes`). The
/// error says which, of `what`.
pub fn trades_by_its_bytes(
    venue: &dyn Venue,
    bench: &Bench,
    pool: &dyn Pool,
    trades: bool,
    what: &str,
) -> Result<(), String> {
    let key = pool.key();
    let account = bench
        .account(&key)
        .ok_or_else(|| format!("{what}: the pool's account {key} is not on the bench"))?;
    let said = venue.trading(Role::Pool, &account.data);
    if said != Some(trades) {
        return Err(format!(
            "{what}: the venue reads the pool's bytes as trading {said:?}, and it is {trades}"
        ));
    }
    check::bytes(venue, pool, &bench.chain(), &bench.clock())
        .map_err(|why| format!("{what}: {why}"))
}

/// **A swap of `input` for the bench's trader, with no slippage at all**:
/// a quote one atom above what the program pays reverts, and one atom
/// below fails the comparison a proof makes.
pub fn request(
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount_in: u64,
    amount_out: u64,
    mode: Mode,
) -> LegReq {
    let output = pool.pair().other(input).expect("a mint of the pool").mint;
    LegReq {
        trader: bench.trader,
        recipient: bench.trader,
        payer: bench.payer,
        input: *input,
        output,
        amount_in,
        amount_out,
        slippage_bps: 0,
        mode,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

/// A leg, and what the runtime answered when it was sent.
#[derive(Debug, Clone)]
pub struct Sent {
    pub leg: Leg,
    /// The instructions the transaction carried to create the leg's token
    /// accounts, each as a caller declares it; none where the leg was sent
    /// alone.
    pub creations: Vec<Creation>,
    /// What the transaction did, or the runtime's error.
    pub outcome: Result<Outcome, String>,
}

/// A leg, and what running it did.
#[derive(Debug, Clone)]
pub struct Ran {
    pub leg: Leg,
    pub outcome: Outcome,
    /// The instructions the transaction carried to create the leg's token
    /// accounts, each as a caller declares it; none where the leg was sent
    /// alone.
    pub creations: Vec<Creation>,
}

impl Sent {
    /// The swap, where the runtime ran it.
    pub fn ran(self) -> Result<Ran, String> {
        Ok(Ran {
            leg: self.leg,
            outcome: self.outcome?,
            creations: self.creations,
        })
    }

    /// **The compute limit `dad-tx` declares for this transaction** from
    /// the leg's own number and every creation it carries. `Err` with the
    /// sum where, with its margin, it is past the most a transaction has:
    /// a caller is refused the transaction before it sends it.
    pub fn limit(&self, pool: &dyn Pool, req: &LegReq) -> Result<u32, u32> {
        let units = LegUnits::of(pool.info(), req, &self.leg);
        budget::compute_limit(&[units], &self.creations).map(|(limit, _)| limit)
    }
}

impl Ran {
    /// What the leg's own instructions burnt: the ones the venue wants
    /// first, and the swap.
    pub fn leg_units(&self) -> u64 {
        self.outcome.units_of_last(self.leg.before.len() + 1)
    }

    /// How far over what the leg declared its instructions burnt, in
    /// thousandths of the declared; 0 where they burnt no more.
    pub fn over_declared_permille(&self) -> u64 {
        let declared = u64::from(self.leg.compute_units).max(1);
        self.leg_units().saturating_sub(declared) * 1_000 / declared
    }

    /// How many token accounts the transaction created: the creations it
    /// carried that did not find their account.
    pub fn created(&self) -> usize {
        created(&self.creations)
    }

    /// **What each creation the transaction carried burnt**, in the order
    /// they were sent: they follow the one instruction of the compute
    /// budget program. `None` where the transaction's instructions are
    /// not the bench's own ([`Bench::run`]): fewer than the creations, the
    /// leg's and that one.
    pub fn creation_units(&self) -> Option<&[u64]> {
        let own = self.leg.before.len() + 1;
        (self.outcome.units.len() == 1 + self.creations.len() + own)
            .then(|| &self.outcome.units[1..=self.creations.len()])
    }
}

/// How many of `creations` create their account.
pub fn created(creations: &[Creation]) -> usize {
    creations
        .iter()
        .filter(|creation| !matches!(creation, Creation::Found { .. }))
        .count()
}

/// The token accounts of `leg` the transaction has to create: the ones
/// at whose address nothing a program made is yet, nothing or lamports
/// alone ([`Bench::holds_no_account`]).
pub fn to_create(bench: &Bench, leg: &Leg) -> u32 {
    leg.token_accounts
        .iter()
        .filter(|account| bench.holds_no_account(&account.address))
        .count() as u32
}

/// **The creations [`Bench::run`] sends beside `leg`**, on the bench as it
/// is: what a proof that runs a leg itself hands the checks, taken before
/// the transaction. A leg with a token account that has no address was
/// never sent.
pub fn creations(bench: &Bench, leg: &Leg) -> Vec<Creation> {
    bench
        .creations(leg)
        .unwrap_or_else(|why| panic!("the creations of a leg: {why}"))
}

/// **Builds the leg of `req` and sends it as a direct swap.** The trader
/// is first given what the leg takes at most, where the input is a token:
/// a native input is paid from the trader's lamports.
///
/// The error is the module's: no leg.
pub fn swap(bench: &mut Bench, pool: &dyn Pool, req: &LegReq) -> Result<Sent, Decline> {
    let side = pool.pair().side(&req.input).expect("a mint of the pool");
    if !side.native {
        let trader = bench.trader;
        bench
            .fund(&trader, &side.mint, &side.token_program, req.max_in())
            .unwrap_or_else(|why| panic!("funding the trader: {why}"));
    }
    let leg = pool.leg(req, &bench.chain(), &bench.clock())?;
    let creations = creations(bench, &leg);
    let outcome = bench.run(&leg);
    Ok(Sent {
        leg,
        creations,
        outcome,
    })
}

/// **Builds the leg of `req` and sends it with nothing beside it**, where
/// every token account it needs is there already: the bench creates the
/// missing ones first, in a transaction of their own, and builds the leg
/// from the chain as that leaves it.
///
/// [`swap`] sends, beside the leg, the creation of each of its token
/// accounts, and the message marks an account writable where any
/// instruction does: the flags the leg's own instruction gives those
/// accounts are not seen. Here they are all the runtime has. A leg whose
/// swap writes to an account it names read-only is refused, and so every
/// module has this proof beside the others.
///
/// The error is the module's: no leg.
pub fn swap_alone(bench: &mut Bench, pool: &dyn Pool, req: &LegReq) -> Result<Sent, Decline> {
    let side = pool.pair().side(&req.input).expect("a mint of the pool");
    if !side.native {
        let trader = bench.trader;
        bench
            .fund(&trader, &side.mint, &side.token_program, req.max_in())
            .unwrap_or_else(|why| panic!("funding the trader: {why}"));
    }
    let first = pool.leg(req, &bench.chain(), &bench.clock())?;
    bench
        .create_token_accounts(&first)
        .unwrap_or_else(|why| panic!("creating the leg's token accounts: {why}"));
    let leg = pool.leg(req, &bench.chain(), &bench.clock())?;
    assert_eq!(
        to_create(bench, &leg),
        0,
        "a token account of the leg is still missing"
    );
    let outcome = bench.run_alone(&leg);
    Ok(Sent {
        leg,
        creations: Vec::new(),
        outcome,
    })
}

/// **The same swap, asked for one atom more than it pays, is refused by
/// the venue's program**: the minimum the leg wrote into its instruction
/// is the request's, where the program reads it. With the output pinned,
/// the swap allowed one atom less than it takes is refused: the maximum
/// is the request's too.
///
/// Every other proof passes on a module that writes no minimum at all.
/// `code` is the venue's own error for that limit. The bench is left as
/// it was; the answer is the program's error, or `Err` where the program
/// ran the swap or the transaction failed for any other reason than that
/// refusal.
pub fn one_atom_short(
    bench: &Bench,
    pool: &dyn Pool,
    req: &LegReq,
    code: u32,
) -> Result<String, String> {
    let leg = pool
        .leg(&short_by_an_atom(req), &bench.chain(), &bench.clock())
        .map_err(|decline| format!("no leg: {decline}"))?;
    venue_refuses(bench, pool, req, &leg, code)
}

/// `req` asked for one atom more than it pays, or, with the output
/// pinned, allowed one atom less than it takes.
pub fn short_by_an_atom(req: &LegReq) -> LegReq {
    match req.mode {
        Mode::ExactIn => LegReq {
            amount_out: req.amount_out + 1,
            ..*req
        },
        Mode::ExactOut => LegReq {
            amount_in: req.amount_in - 1,
            ..*req
        },
    }
}

/// **The venue's own program refuses `leg` for its limit**, built for a
/// request one atom short of `req` by a caller that holds whatever it
/// holds. The trader has what `req` itself takes: it is not for want of
/// tokens that the program refuses. The bench is left as it was.
///
/// The refusal is the venue's when its program is the one whose error it
/// is, and the error is `code`, the program's own for a swap past its
/// limit. A program the venue calls that fails inside the venue's
/// instruction (the System program for want of lamports, a token program
/// for want of tokens) fails the transaction under the venue's name too,
/// and says nothing of the limit: it is no proof.
pub fn venue_refuses(
    bench: &Bench,
    pool: &dyn Pool,
    req: &LegReq,
    leg: &Leg,
    code: u32,
) -> Result<String, String> {
    let mut bench = bench.clone();
    let side = pool.pair().side(&req.input).expect("a mint of the pool");
    if !side.native {
        let trader = bench.trader;
        bench.fund(&trader, &side.mint, &side.token_program, req.max_in())?;
    }
    match bench.run(leg) {
        Err(why) if is_the_venues(&why, &pool.info().program, code) => Ok(why),
        Err(why) => Err(format!(
            "refused, and not by the venue's program with its error {code}: {why}"
        )),
        Ok(_) => Err("the program ran a swap that pays one atom less than its minimum".into()),
    }
}

/// **A mint of `pool` its issuer pauses is refused by both**: each mint
/// of the pair that carries `Pausable` is written paused; the module's
/// quote of `amount`, each way, is `inactive`, and the leg built before
/// the pause fails in Token-2022 with its error for it. How many swaps
/// were refused; the error says which was not.
pub fn a_paused_mint_is_refused(
    fresh: &Bench,
    pool: &dyn Pool,
    amount: u64,
) -> Result<usize, String> {
    /// Token-2022's `MintPaused`.
    const MINT_PAUSED: u32 = 67;
    const PAUSABLE: u16 = 26;
    let pair = pool.pair();
    let mut refused = 0;
    for mint in [pair.base.mint, pair.quote.mint] {
        let mut account = fresh.account(&mint).ok_or("a mint the bench has not")?;
        // Past the base and its type: each extension is a type, a length
        // and its value; `Pausable` is an authority and the flag.
        let mut at = 166;
        let word = |data: &[u8], at: usize| {
            let bytes = data.get(at..at + 2)?;
            Some(u16::from_le_bytes([bytes[0], bytes[1]]))
        };
        let flag = loop {
            match (word(&account.data, at), word(&account.data, at + 2)) {
                (Some(PAUSABLE), Some(_)) => break Some(at + 4 + 32),
                (Some(1..), Some(len)) => at += 4 + usize::from(len),
                _ => break None,
            }
        };
        let Some(flag) = flag else { continue };
        account.data[flag] = 1;
        let mut paused = fresh.clone();
        paused
            .svm
            .set_account(mint, account)
            .map_err(|why| format!("{why:?}"))?;
        for input in [pair.base.mint, pair.quote.mint] {
            let what = format!("{mint} paused, {input} in");
            let answer = quote(&paused, pool, &input, amount, Mode::ExactIn, Walk::WIDEST);
            if !matches!(answer, Err(Refusal::Inactive(_))) {
                return Err(format!("{what}: the module answered {answer:?}"));
            }
            let mut bench = paused.clone();
            let req = request(&bench, pool, &input, amount, 1, Mode::ExactIn);
            let leg = pool
                .leg(&req, &fresh.chain(), &fresh.clock())
                .map_err(|why| format!("{what}: {why:?}"))?;
            let side = pair.side(&input).ok_or("a mint of the pool")?;
            let trader = bench.trader;
            bench.fund(&trader, &input, &side.token_program, amount)?;
            match bench.run(&leg) {
                Err(why) if is_the_venues(&why, &TOKEN_2022_PROGRAM, MINT_PAUSED) => refused += 1,
                ran => return Err(format!("{what}: the program answered {:?}", ran.err())),
            }
        }
    }
    Ok(refused)
}

/// Whether `why`, the bench's word for a transaction that failed
/// ([`Bench::send`]), is `program`'s own error `code`: the instruction
/// failed with that code, and the program whose error it is is `program`.
pub fn is_the_venues(why: &str, program: &Address, code: u32) -> bool {
    let Some((error, whose)) = why.split_once(" | ") else {
        return false;
    };
    error.starts_with("InstructionError(")
        && error.ends_with(&format!(", Custom({code}))"))
        && whose == format!("Program {program} failed: custom program error: {code:#x}")
}

/// Whether `why` is an error of `program`'s own, whatever its code: the
/// program whose error it is is `program`, and the error is one a program
/// raises, not the runtime's (the compute meter, an account it may not
/// write).
pub fn is_an_error_of(why: &str, program: &Address) -> bool {
    why.split_once(" | ").is_some_and(|(error, whose)| {
        error.starts_with("InstructionError(")
            && error.contains(", Custom(")
            && whose.starts_with(&format!(
                "Program {program} failed: custom program error: 0x"
            ))
    })
}

/// **The same leg with another amount written where it says its input
/// is** ([`Leg::amount_in_at`], masked by [`Leg::amount_in_mask`] where
/// the leg says so): what a route does to a leg that is not
/// its first, with what the leg before delivered. The trader holds the
/// larger of the two amounts; the leg is built for one atom of output, so
/// that the program runs it whatever the amount buys.
///
/// The error is the module's (no leg, or a leg that says its data goes
/// verbatim) or the runtime's.
pub fn with_input(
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
    if !side.native {
        let trader = bench.trader;
        bench.fund(
            &trader,
            &side.mint,
            &side.token_program,
            amount.max(req.amount_in),
        )?;
    }
    let mut leg = pool
        .leg(&loose, &bench.chain(), &bench.clock())
        .map_err(|decline| format!("no leg: {decline}"))?;
    let at = usize::from(leg.amount_in_at.ok_or("the leg's data goes verbatim")?);
    let place = leg
        .swap
        .data
        .get_mut(at..at + 8)
        .ok_or("the leg says its input is past its data")?;
    let mask = leg.amount_in_mask.unwrap_or(0);
    if place != (req.amount_in ^ mask).to_le_bytes() {
        return Err("the leg's input is not where the leg says".into());
    }
    place.copy_from_slice(&(amount ^ mask).to_le_bytes());
    let creations = creations(bench, &leg);
    let outcome = bench.run(&leg)?;
    Ok(Ran {
        leg,
        outcome,
        creations,
    })
}

/// The most times over what its instructions burn a leg may declare
/// them: a caller pays its priority fee on the limit.
pub const OVER_DECLARED_MOST: u64 = 3;

/// **What holds for every swap a proof runs**, whatever its venue.
/// `takes` and `pays` are the swap's own amounts, as the proof holds them
/// to the quote.
///
/// - nothing of the trader's moved but what the leg says
///   ([`trader_is_safe`]), and the leg's source lost no more than the swap
///   takes;
/// - the leg says where the swap takes from and pays into (the trader's
///   wallet where a side is native) and under which token programs;
/// - no lamports left the payer beyond the fee, the swap's own amounts
///   where a side is native and the payer is the trader, the rent of the
///   token accounts the transaction created, and the rent the leg
///   declares for its own instructions (`payer_rent`), which is a
///   ceiling; and a trader who is not the payer gave and received the
///   swap's own amounts and nothing else;
/// - the transaction, with the two more compute-budget instructions a
///   caller may send, burnt no more compute than `dad-tx` declares for it
///   from the leg's own number and from every instruction it carried to
///   create a token account, the ones that found their account among
///   them; each of those instructions burnt what `dad-tx` declares for
///   it; and a leg that says what it burns does not declare more than
///   [`OVER_DECLARED_MOST`] times what its instructions burnt;
/// - every program the transaction named is one its module or `dad-tx`
///   declares an image for, so that the bytes a caller declares it loads
///   count them all.
///
/// The two halves are [`moves_what_the_leg_says`] and
/// [`burns_what_is_declared`]: a proof that runs a swap `dad-tx` would
/// not let through holds it to the first alone, and says so.
pub fn holds(
    bench: &Bench,
    case: &Case,
    pool: &dyn Pool,
    req: &LegReq,
    ran: &Ran,
    amounts: (u64, u64),
) -> Result<(), String> {
    moves_what_the_leg_says(bench, case, pool, req, ran, amounts)?;
    burns_what_is_declared(pool, req, ran)?;
    creations_burn_to_the_unit(bench, ran)
}

/// **Every point of [`holds`] but the compute**: the trader, the leg's
/// accounts and token programs, the lamports, and the programs named.
pub fn moves_what_the_leg_says(
    bench: &Bench,
    case: &Case,
    pool: &dyn Pool,
    req: &LegReq,
    ran: &Ran,
    (takes, pays): (u64, u64),
) -> Result<(), String> {
    trader_is_safe(bench, &ran.leg, &ran.outcome)?;
    let pair = pool.pair();
    let input = pair.side(&req.input).expect("a mint of the pool");
    let output = pair.side(&req.output).expect("a mint of the pool");
    let leg = &ran.leg;
    if input.native && leg.source != req.trader {
        return Err("the source of a native input is not the trader's wallet".into());
    }
    if output.native && leg.destination != req.trader {
        return Err("the destination of a native output is not the trader's wallet".into());
    }
    if (leg.input_token_program, leg.output_token_program)
        != (input.token_program, output.token_program)
    {
        return Err("the leg names other token programs than the pool's sides".into());
    }
    let lost = -ran.outcome.token_delta(&leg.source);
    if !input.native && lost > i128::from(takes) {
        return Err(format!(
            "the leg's source lost {lost}, and the swap takes {takes}"
        ));
    }
    let beyond = lamports_beyond(bench, pool, req, ran, (takes, pays));
    if beyond < 0 || beyond > i128::from(leg.payer_rent) {
        return Err(format!(
            "{beyond} lamports left the payer beyond the fee, the swap's amounts and the token \
             accounts' rent, and the leg declares {} for its own instructions",
            leg.payer_rent
        ));
    }
    if bench.payer != bench.trader {
        let mut own = -ran.outcome.lamport_delta(&bench.trader);
        if input.native {
            own -= i128::from(takes);
        }
        if output.native && req.recipient == bench.trader {
            own += i128::from(pays);
        }
        if own != 0 {
            return Err(format!(
                "{own} lamports left the trader, who is not the payer, beyond the swap's amounts"
            ));
        }
    }
    let info = pool.info();
    for key in ran.outcome.lamports.keys() {
        if case.programs.contains_key(key) && !has_an_image(info, key) {
            return Err(format!(
                "{key}: a program the leg names and nobody declares"
            ));
        }
    }
    Ok(())
}

/// **The compute of [`holds`]**: the transaction burnt no more than
/// `dad-tx` declares for it from the leg's own number and from every
/// creation it carried; each of those creations burnt what `dad-tx`
/// declares for it ([`creations_burn_what_is_declared`]); and the leg does
/// not declare several times what its instructions burnt.
pub fn burns_what_is_declared(pool: &dyn Pool, req: &LegReq, ran: &Ran) -> Result<(), String> {
    let leg = &ran.leg;
    let info = pool.info();
    let units = LegUnits::of(info, req, leg);
    let (limit, _) = budget::compute_limit(&[units], &ran.creations)
        .map_err(|over| format!("the declared compute, {over}, is more than a transaction has"))?;
    // The bench sends one instruction of the compute budget program; a
    // caller sends up to three (the limit, the price, the bytes loaded).
    let burnt = ran.outcome.compute_units + 2 * COMPUTE_BUDGET_INSTRUCTION_UNITS;
    if burnt > u64::from(limit) {
        return Err(format!(
            "burnt {burnt} compute units, and the limit declared from the leg is {limit}"
        ));
    }
    let own = ran.leg_units();
    if own == 0 {
        return Err("the leg's instructions logged no compute".into());
    }
    creations_burn_what_is_declared(ran)?;
    // A leg that declares the most there is says "not known": a walk
    // built without its quote's turns, and no other leg. Any other is
    // held to what it burnt.
    let not_known = units == LegUnits::Unknown;
    if not_known && !(info.kind == Kind::Walk && req.walk_steps.is_none()) {
        return Err(format!(
            "the leg declares {} compute units, \"not known\", and it is not a walk built \
             without its turns",
            leg.compute_units
        ));
    }
    if !not_known && u64::from(leg.compute_units) > OVER_DECLARED_MOST * own {
        return Err(format!(
            "the leg declares {} compute units and its instructions burnt {own}",
            leg.compute_units
        ));
    }
    Ok(())
}

/// **How far under what `dad-tx` declares for it a creation burns, at the
/// most.** `dad-tx` declares each kind at the highest it was measured
/// at, and this is how far under that the kind was measured: what the
/// payer being the account's owner, the mint and the account's own
/// fields move ([`dad_tx::budget::COMPUTE_UNITS_ACCOUNT_FOUND`] and the
/// constants after it say which). A creation that burns less than this
/// under its number is not the kind the bench said it sent, or the
/// number is padded.
///
/// Under Token-2022 a creation moves with the mint's extensions: 2,968
/// between the recorded mints, the payer being the owner or not, and
/// 2,193 more down to a mint written with no extension at all. Where the
/// address holds lamports that cover the account's rent the associated
/// token program sends none, 1,746 less than `dad-tx` declares for an
/// address with lamports.
pub fn creation_may_be_under(creation: &Creation) -> u64 {
    let made = |token_program: &Address| {
        if *token_program == dad_token::address::TOKEN_PROGRAM {
            114
        } else {
            2_968 + 2_193
        }
    };
    match creation {
        Creation::Found { .. } => 175,
        Creation::Made { token_program, .. } => made(token_program),
        Creation::Funded { token_program, .. } => made(token_program) + 1_746,
    }
}

/// **Each creation the transaction carried burnt what `dad-tx` declares
/// for it**: no more, and under it by no more than its kind moves
/// ([`creation_may_be_under`]). The burn is the associated token
/// program's own line in the runtime's log.
///
/// The second half is what makes the first a proof: a bench that told
/// `dad-tx` of an account created where the instruction found one would
/// be handed a limit with room to spare, and every swap would pass.
pub fn creations_burn_what_is_declared(ran: &Ran) -> Result<(), String> {
    let burnt = ran.creation_units().ok_or_else(|| {
        format!(
            "{} instructions logged, and the transaction is said to carry {} creations beside \
             the leg's {}: it is not the bench's own",
            ran.outcome.units.len(),
            ran.creations.len(),
            ran.leg.before.len() + 1
        )
    })?;
    // An account found burns a unit less where the leg writes its mint, as
    // one that mints or burns does (`dad_tx::budget`), and one created up to
    // three: each program it calls is handed the mint.
    let writes = |mint: &Address| {
        (ran.leg.before.iter().chain([&ran.leg.swap]))
            .flat_map(|ix| &ix.accounts)
            .any(|meta| meta.is_writable && meta.pubkey == *mint)
    };
    for (at, (creation, burnt)) in ran.creations.iter().zip(burnt).enumerate() {
        let declared = u64::from(creation.units());
        let under = declared.checked_sub(*burnt).ok_or_else(|| {
            format!("a creation burnt {burnt} compute units, and {declared} is declared for it: {creation:?}")
        })?;
        let written = (ran.leg.token_accounts.get(at)).is_some_and(|account| writes(&account.mint));
        let of_a_mint_written = match creation {
            _ if !written => 0,
            Creation::Found { .. } => 1,
            Creation::Made { .. } | Creation::Funded { .. } => 3,
        };
        let most = creation_may_be_under(creation) + of_a_mint_written;
        if under > most {
            return Err(format!(
                "a creation burnt {burnt} compute units, {under} under the {declared} declared \
                 for it, where its kind moves by {most}: {creation:?}"
            ));
        }
    }
    Ok(())
}

/// How many bytes `a` and `b` start with in common.
fn starts_alike(a: &Address, b: &Address) -> u64 {
    a.as_ref()
        .iter()
        .zip(b.as_ref())
        .take_while(|(a, b)| a == b)
        .count() as u64
}

/// What creating an account of a mint burnt, by the mint, its token
/// program and its bytes.
type Made = BTreeMap<(Address, Address, [u8; 32]), u64>;

std::thread_local! {
    /// What [`made_for`] measured, once for each mint.
    static MADE: std::cell::RefCell<Made> = const { std::cell::RefCell::new(BTreeMap::new()) };
}

/// **What creating a token account of `mint` burns, measured**: for a
/// wallet nobody has, at an address of one try that starts with another
/// byte than the mint's and than the payer's, with nothing at it and
/// another wallet paying. It is the mint's own number: under Token-2022
/// it moves with the mint's extensions, and nothing else of a creation
/// does. Measured on a copy of `bench`, once for a mint's bytes.
pub fn made_for(bench: &Bench, mint: &Address, token_program: &Address) -> Result<u64, String> {
    let bytes = bench
        .account(mint)
        .map(|account| crate::case::sha256(&account.data))
        .ok_or_else(|| format!("{mint}: the mint is not on the bench"))?;
    let key = (*mint, *token_program, bytes);
    if let Some(known) = MADE.with(|made| made.borrow().get(&key).copied()) {
        return Ok(known);
    }
    // Wallets nobody has, tried in turn: the same bytes but the first
    // eight, counted up.
    let (owner, account) = (0u64..)
        .find_map(|n| {
            let mut owner = [0x5A; 32];
            owner[..8].copy_from_slice(&n.to_le_bytes());
            let owner = Address::new_from_array(owner);
            let (account, bump) = dad_token::pda::ata_with_bump(&owner, token_program, mint)?;
            (bump == 255
                && starts_alike(&account, mint) == 0
                && starts_alike(&account, &bench.payer) == 0
                && bench.account(&account).is_none()
                && owner != bench.payer)
                .then_some((owner, account))
        })
        .ok_or("no wallet to measure a creation with")?;
    let mut copy = bench.clone();
    let (create, creation) = dad_tx::ix::create_associated_account(
        &bench.payer,
        &owner,
        mint,
        token_program,
        &copy.chain(),
    )
    .ok_or_else(|| format!("{account}: no instruction to measure a creation with"))?;
    if !matches!(creation, Creation::Made { .. }) {
        return Err(format!("{account}: not an address with nothing at it"));
    }
    let burnt = copy.send(&[create])?.units[0];
    MADE.with(|made| made.borrow_mut().insert(key, burnt));
    Ok(burnt)
}

/// **What a creation burns, to the unit**: the model of what the
/// associated token program and the token program under it burn for
/// `creation` of `account`, in the transaction `outcome` is of, on
/// `bench` as that transaction left it. `dad-tx` declares a creation at
/// the highest its kind was measured at; this is the whole of what moves
/// it, and why a kind has a highest:
///
/// - where the account is there: 2,937 units, 19 more under Token-2022,
///   99 less where the payer is its owner, one more for a native account,
///   26 for a delegate, 30 for a close authority;
/// - where it is created: what creating an account of its mint burns
///   ([`made_for`]), 101 less where the payer is its owner, and 9 more
///   for each byte the account's address starts with as the mint's does,
///   and as the payer's does where the payer sends it lamports: a
///   program that calls another finds each account it names among the
///   ones it holds by comparing addresses a byte at a time, and the
///   account is compared with the mint where the token program is handed
///   both, and with the payer where the system program is;
/// - where lamports were at the address: 3,081 more than that where they
///   were short of the account's rent, and 1,335 where they covered it,
///   the payer sending none;
/// - 1,500 for each address the associated token program tried;
/// - and, less than that, what the rest of the transaction says of the
///   instruction's accounts. A program is handed each account as the
///   message marks it, and reading "yes" is one unit cheaper than
///   reading "no": where another instruction has the account's owner
///   sign, or names it or the mint as written to, the creation burns one
///   unit less for each where the account is there, and two for each of
///   the owner's and three for the mint's where it is created, for the
///   token program reads them again. The payer's own account is counted
///   above, the payer signing and being written to in every transaction.
///
/// `Err` where `creation` is not what the instruction met: a kind that
/// says an account was there and none was, or the other way, or lamports
/// where there were none.
pub fn creation_model(
    bench: &Bench,
    outcome: &Outcome,
    account: &TokenAccount,
    creation: &Creation,
) -> Result<u64, String> {
    let token_2022 = account.token_program != dad_token::address::TOKEN_PROGRAM;
    let own = bench.payer == account.owner;
    let tries = u64::from(creation.tries());
    // What the message says of the owner and of the mint beyond what the
    // creation itself does, which names both as only read.
    let said = |of: &Address| {
        u64::from(outcome.signers.contains(of)) + u64::from(outcome.written.contains(of))
    };
    let (of_the_owner, of_the_mint) = (
        if own { 0 } else { said(&account.owner) },
        said(&account.mint),
    );
    let before = outcome
        .tokens
        .get(&account.address)
        .and_then(|(before, _)| *before);
    match creation {
        Creation::Found { .. } => {
            let found = before.ok_or_else(|| {
                format!(
                    "{}: said found, and no token account was there",
                    account.address
                )
            })?;
            Ok(2_937 + 19 * u64::from(token_2022) - 99 * u64::from(own)
                + u64::from(found.native)
                + 26 * u64::from(found.delegate.is_some())
                + 30 * u64::from(found.close_authority.is_some())
                + 1_500 * tries
                - of_the_owner
                - of_the_mint)
        }
        Creation::Made { .. } | Creation::Funded { .. } => {
            if before.is_some() {
                return Err(format!(
                    "{}: said created, and a token account was there",
                    account.address
                ));
            }
            let lamports = outcome
                .lamports
                .get(&account.address)
                .map_or(0, |(before, _)| *before);
            // The rent of the account made: of its length, or, where
            // the transaction that made it closed it again (a wrap and
            // its unwrap), of the length its mint makes it.
            let len = match bench.account(&account.address) {
                Some(made) => made.data.len(),
                None => {
                    let mint = bench
                        .account(&account.mint)
                        .ok_or_else(|| format!("{}: no mint", account.mint))?;
                    dad_token::mint::token_account_len(&mint.data, &account.token_program)
                        .map_err(|e| format!("{}: {}", account.mint, e.reason()))?
                        .ok_or_else(|| format!("{}: a mint that sizes no account", account.mint))?
                }
            };
            let rent = bench.svm.minimum_balance_for_rent_exemption(len);
            // What the lamports cost, and whether the payer sends any:
            // an address that holds its rent is sent none.
            let (for_the_lamports, paid) = match (creation, lamports) {
                (Creation::Made { .. }, 0) => (0, true),
                (Creation::Funded { .. }, 1..) if lamports < rent => (3_081, true),
                (Creation::Funded { .. }, 1..) => (1_335, false),
                _ => {
                    return Err(format!(
                        "{}: {creation:?}, and {lamports} lamports were at its address",
                        account.address
                    ))
                }
            };
            let alike = starts_alike(&account.address, &account.mint)
                + if paid {
                    starts_alike(&account.address, &bench.payer)
                } else {
                    0
                };
            Ok(
                made_for(bench, &account.mint, &account.token_program)? - 101 * u64::from(own)
                    + 9 * alike
                    + for_the_lamports
                    + 1_500 * (tries - 1)
                    - 2 * of_the_owner
                    - 3 * of_the_mint,
            )
        }
    }
}

/// **Each creation the transaction carried burnt what the model says, to
/// the unit** ([`creation_model`]). A bench that told `dad-tx` of another
/// kind than the instruction met, or of another bump than the address's,
/// does not pass this by a unit. The model's own numbers are held to the
/// programs by `tests/token.rs`, on every mint the cases hold.
pub fn creations_burn_to_the_unit(bench: &Bench, ran: &Ran) -> Result<(), String> {
    let Some(burnt) = ran.creation_units() else {
        return Ok(());
    };
    for ((account, creation), burnt) in ran.leg.token_accounts.iter().zip(&ran.creations).zip(burnt)
    {
        let model = creation_model(bench, &ran.outcome, account, creation)?;
        if *burnt != model {
            return Err(format!(
                "a creation burnt {burnt} compute units, and the model says {model}: \
                 {creation:?} of {}",
                account.address
            ));
        }
    }
    Ok(())
}

/// Whether `program` is one `info`'s module or `dad-tx` declares an image
/// for: the venue's own, one its instruction names, or one of the
/// programs every transaction is written with.
fn has_an_image(info: &Info, program: &Address) -> bool {
    *program == info.program
        || info.also_loads.iter().any(|(named, _)| named == program)
        || budget::image(program).is_some()
}

/// **The lamports that left the payer's wallet for the leg's own
/// instructions**: what it lost, less the transaction's fee, less the
/// rent of the token accounts the transaction created (what the lamports
/// at an address funded beforehand lacked of it), and, where the
/// payer is the trader, less what the swap takes where the input is
/// native, plus what it pays where the output is. It is what a venue
/// charged on top of the swap: an account it keeps for each trader, an
/// account it extends.
///
/// A token account the transaction created cost the payer its rent, or,
/// where its address held lamports already, what they lacked of it.
pub fn lamports_beyond(
    bench: &Bench,
    pool: &dyn Pool,
    req: &LegReq,
    ran: &Ran,
    (takes, pays): (u64, u64),
) -> i128 {
    let pair = pool.pair();
    let native = |mint: &Address| pair.side(mint).expect("a mint of the pool").native;
    let mut beyond = -ran.outcome.lamport_delta(&bench.payer) - i128::from(ran.outcome.fee);
    if bench.payer == bench.trader {
        if native(&req.input) {
            beyond -= i128::from(takes);
        }
        if native(&req.output) && req.recipient == bench.trader {
            beyond += i128::from(pays);
        }
    }
    // A token account the transaction created was no token account
    // before it, and is one after: at its address there was nothing, or
    // lamports alone, of which the creation took what they lacked of its
    // rent.
    for account in &ran.leg.token_accounts {
        let created = matches!(
            ran.outcome.tokens.get(&account.address),
            Some((None, Some(_)))
        );
        let made = bench.account(&account.address);
        let before = ran.outcome.lamports.get(&account.address);
        if let (true, Some(made), Some((before, _))) = (created, made, before) {
            let rent = bench
                .svm
                .minimum_balance_for_rent_exemption(made.data.len());
            beyond -= i128::from(rent.saturating_sub(*before));
        }
    }
    beyond
}

#[cfg(test)]
mod tests {
    use super::*;
    use dad_token::address::TOKEN_PROGRAM;
    use solana_instruction::Instruction;
    use std::collections::BTreeMap;

    /// One atom, and no more: an output asked one atom higher, or, with
    /// the output pinned, an input allowed one atom lower.
    #[test]
    fn a_request_is_made_one_atom_short() {
        let nobody = Address::default();
        let req = LegReq {
            trader: nobody,
            recipient: nobody,
            payer: nobody,
            input: nobody,
            output: nobody,
            amount_in: 1_000,
            amount_out: 500,
            slippage_bps: 0,
            mode: Mode::ExactIn,
            walk_steps: None,
            walk: Walk::WIDEST,
        };
        let short = short_by_an_atom(&req);
        assert_eq!((short.amount_in, short.amount_out), (1_000, 501));
        let pinned = LegReq {
            mode: Mode::ExactOut,
            ..req
        };
        let short = short_by_an_atom(&pinned);
        assert_eq!((short.amount_in, short.amount_out), (999, 500));
    }

    /// A refusal is the venue's own for its limit by the program whose
    /// error it is and by the code, both whole: not a code that only
    /// starts the same, not the same code from a program the venue
    /// called, not the runtime's own error under the venue's name.
    #[test]
    fn a_refusal_is_the_venues_by_its_program_and_its_code() {
        let venue = Address::new_from_array([7; 32]);
        let called = Address::new_from_array([8; 32]);
        let failed = |program: &Address, code: u32| {
            format!(
                "InstructionError(3, Custom({code})) | Program {program} failed: custom program \
                 error: {code:#x}"
            )
        };
        assert!(is_the_venues(&failed(&venue, 6_018), &venue, 6_018));
        assert!(is_an_error_of(&failed(&venue, 6_018), &venue));
        assert!(!is_the_venues(&failed(&venue, 6_019), &venue, 6_018));
        assert!(is_an_error_of(&failed(&venue, 6_019), &venue));
        // 0x1782 and 0x17820; 601 and 6,018.
        assert!(!is_the_venues(&failed(&venue, 0x1_7820), &venue, 0x1782));
        assert!(!is_the_venues(&failed(&venue, 6_018), &venue, 601));
        // The same code, raised by a program the venue called.
        assert!(!is_the_venues(&failed(&called, 6_018), &venue, 6_018));
        assert!(!is_an_error_of(&failed(&called, 6_018), &venue));
        assert!(!is_the_venues(&failed(&called, 1), &venue, 1));
        // The compute meter, under the venue's name.
        let meter = format!(
            "InstructionError(3, ProgramFailedToComplete) | Program {venue} failed: exceeded CUs \
             meter at BPF instruction"
        );
        assert!(!is_the_venues(&meter, &venue, 6_018));
        assert!(!is_an_error_of(&meter, &venue));
        // An error of the transaction, with no program to name.
        assert!(!is_the_venues(
            "InsufficientFundsForRent { account_index: 1 } | ",
            &venue,
            6_018
        ));
        assert!(!is_an_error_of("AccountNotFound | ", &venue));
        assert!(!is_the_venues("", &venue, 6_018));
    }

    fn ran(declared: u32, before: usize, units: &[u64]) -> Ran {
        let nothing = Instruction {
            program_id: TOKEN_PROGRAM,
            accounts: Vec::new(),
            data: Vec::new(),
        };
        Ran {
            leg: Leg {
                swap: nothing.clone(),
                amount_in_at: None,
                amount_in_mask: None,
                source: Address::default(),
                destination: Address::default(),
                input_token_program: TOKEN_PROGRAM,
                output_token_program: TOKEN_PROGRAM,
                before: vec![nothing; before],
                token_accounts: Vec::new(),
                payer_rent: 0,
                rent_ahead: 0,
                compute_units: declared,
            },
            outcome: Outcome {
                compute_units: units.iter().sum(),
                units: units.to_vec(),
                fee: 0,
                signers: Vec::new(),
                written: Vec::new(),
                lamports: BTreeMap::new(),
                tokens: BTreeMap::new(),
                bytes: 0,
                logs: Vec::new(),
                inner: Vec::new(),
            },
            creations: Vec::new(),
        }
    }

    /// **The creations a transaction carried are the instructions after
    /// the compute budget's**, as many as the bench said, and each is held
    /// to its own number: no more, and under it by no more than its kind
    /// moves. A transaction of another shape than the bench's has none to
    /// read.
    #[test]
    fn a_creation_is_held_to_its_number_from_both_sides() {
        use dad_token::address::TOKEN_2022_PROGRAM;
        let found = Creation::Found { bump: 254 };
        let made = Creation::Made {
            bump: 255,
            token_program: TOKEN_2022_PROGRAM,
        };
        let funded = Creation::Funded {
            bump: 251,
            token_program: TOKEN_PROGRAM,
        };
        assert_eq!(
            [found, made, funded].map(|creation| creation.units()),
            [6_013, 21_008, 22_608]
        );
        assert_eq!(created(&[found, made, funded]), 2);
        assert_eq!(created(&[found, found]), 0);
        assert_eq!(
            [found, made, funded].map(|creation| creation_may_be_under(&creation)),
            [175, 5_161, 1_860]
        );
        // The compute budget's, the three creations, an instruction the
        // venue wants first, the swap.
        let sent = |burnt: [u64; 3]| {
            let mut ran = ran(
                100_000,
                1,
                &[0, burnt[0], burnt[1], burnt[2], 30_000, 60_000],
            );
            ran.creations = vec![found, made, funded];
            ran
        };
        let at_their_numbers = sent([6_013, 21_008, 22_608]);
        assert_eq!(at_their_numbers.created(), 2);
        assert_eq!(
            at_their_numbers.creation_units(),
            Some(&[6_013, 21_008, 22_608][..])
        );
        assert_eq!(at_their_numbers.leg_units(), 90_000);
        assert_eq!(creations_burn_what_is_declared(&at_their_numbers), Ok(()));
        // As far under as each kind moves, and a unit further.
        let least = sent([6_013 - 175, 21_008 - 5_161, 22_608 - 1_860]);
        assert_eq!(creations_burn_what_is_declared(&least), Ok(()));
        for (at, kind) in [found, made, funded].into_iter().enumerate() {
            let mut over = [6_013, 21_008, 22_608];
            over[at] += 1;
            assert_eq!(
                creations_burn_what_is_declared(&sent(over)),
                Err(format!(
                    "a creation burnt {} compute units, and {} is declared for it: {kind:?}",
                    over[at],
                    over[at] - 1
                ))
            );
            let mut under = [6_013 - 175, 21_008 - 5_161, 22_608 - 1_860];
            under[at] -= 1;
            let refused = creations_burn_what_is_declared(&sent(under)).unwrap_err();
            assert!(
                refused.starts_with(&format!("a creation burnt {} compute units, ", under[at]))
                    && refused.ends_with(&format!("{kind:?}"))
                    && refused.contains("where its kind moves by"),
                "{refused}"
            );
        }
        // A transaction that is not the bench's own: one creation more
        // or less than its instructions have room for.
        for creations in [vec![found, made], vec![found, made, funded, found]] {
            let mut other = sent([6_013, 21_008, 22_608]);
            other.creations = creations;
            assert_eq!(other.creation_units(), None);
            let refused = creations_burn_what_is_declared(&other).unwrap_err();
            assert!(refused.ends_with("it is not the bench's own"), "{refused}");
        }
        // A leg sent alone carried none, and has none to hold.
        let alone = ran(100_000, 0, &[0, 60_000]);
        assert_eq!(
            (alone.created(), alone.creation_units()),
            (0, Some(&[][..]))
        );
        assert_eq!(creations_burn_what_is_declared(&alone), Ok(()));
    }

    /// A program has an image where its venue's module declares one, for
    /// itself or for a program its instruction names, or `dad-tx` does.
    #[test]
    fn a_program_has_an_image_where_somebody_declares_one() {
        use dad_venue::{Image, Inverse, Kind, PinsOutput, SignerBound, VenueId};
        let key = |n: u8| Address::new_from_array([n; 32]);
        static ALSO: [(Address, Image); 2] = [
            (Address::new_from_array([2; 32]), Image::Account(1)),
            (Address::new_from_array([3; 32]), Image::Account(1)),
        ];
        let info = Info {
            id: VenueId(200),
            name: "Example",
            label: "Example",
            aliases: &[],
            program: key(1),
            image: Image::Account(1),
            also_loads: &ALSO,
            kind: Kind::Vaults,
            inverse: Inverse::Closed,
            pins_output: PinsOutput {
                buy: false,
                sell: false,
            },
            signer_bound_output: SignerBound::NEITHER,
            watch: &[],
            proved: &[],
            words: dad_venue::Words::OF_ITS_KIND,
        };
        for declared in [key(1), key(2), key(3), TOKEN_PROGRAM] {
            assert!(has_an_image(&info, &declared), "{declared}");
        }
        assert!(!has_an_image(&info, &key(4)));
        let alone = Info {
            also_loads: &[],
            ..info
        };
        assert!(!has_an_image(&alone, &key(2)));
    }

    /// What a leg burnt is what its own instructions burnt, the ones the
    /// venue wants first and the swap; and how far over what it declared,
    /// in thousandths of that.
    #[test]
    fn a_legs_burn_is_its_own_instructions() {
        // The compute budget's, an account's creation, the swap.
        let alone = ran(100_000, 0, &[0, 20_345, 105_500]);
        assert_eq!(alone.leg_units(), 105_500);
        assert_eq!(alone.over_declared_permille(), 55);
        // With an instruction the venue wants first.
        let with_before = ran(100_000, 1, &[0, 20_345, 30_000, 80_000]);
        assert_eq!(with_before.leg_units(), 110_000);
        assert_eq!(with_before.over_declared_permille(), 100);
        // Under what it declared, and exactly at it: not over.
        assert_eq!(ran(100_000, 0, &[0, 99_999]).over_declared_permille(), 0);
        assert_eq!(ran(100_000, 0, &[0, 100_000]).over_declared_permille(), 0);
        assert_eq!(ran(100_000, 0, &[0, 100_099]).over_declared_permille(), 0);
        assert_eq!(ran(100_000, 0, &[0, 100_100]).over_declared_permille(), 1);
        // A leg that declares nothing is over by all it burnt.
        assert_eq!(ran(0, 0, &[0, 5]).over_declared_permille(), 4_000);
    }
}
