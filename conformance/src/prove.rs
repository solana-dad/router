//! **The proof of a new build**: whether a build of a program that no
//! module names does, on everything the router depends on, what the build
//! the modules following the program were proved on does.
//!
//! A router holds a venue out of routes from the slot its program is
//! upgraded until the build it runs is proved (`docs/upgrade.md`). Not
//! every upgrade changes what a swap does: this is what proves, with no
//! person in the loop, an upgrade that changes nothing, and names the
//! first trades of one that changes something. The tool that runs it is
//! `cargo run --bin prove`; this is what it is made of, held to its words
//! without a node.
//!
//! - **The differential**: the same trades run through the proved build
//!   and the new one, from the same state, and everything the router
//!   depends on compared ([`Seen`]): the runtime's answer (its error and
//!   the program whose error it is); every account the transaction names,
//!   its lamports, its length and its bytes; the events, what the
//!   programs logged as data, returned, or called with their data (an
//!   event a program logs by calling itself is one); and, apart, the
//!   compute, held on the new build to what the module declares. The
//!   trades are of two kinds:
//!   - [`trades`]: on every recorded case of every module that follows
//!     the program, every pool each way and in each mode the module
//!     builds, a ladder of amounts and a draw of others by their length
//!     in bits, each sent on both builds and held, on the new one, to
//!     everything a swap is held to ([`crate::proof::holds`]) where the
//!     proved one is;
//!   - each module's own proofs, its search grids among them, run once on
//!     the builds the cases name and once with the new build in its
//!     place ([`UPGRADE`]), every transaction written down
//!     ([`TRANSCRIPT`]) and the two transcripts compared ([`compare`]).
//! - **Fresh cases**: every case of those modules recorded again at a
//!   fresh slot, on the new build, and [`trades`] run on them: a layout
//!   the new build writes that the old states do not hold is met there.
//!
//! The verdict is `equivalent` where nothing differs anywhere and every
//! proof passes; `differs` names the first trades that differ.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use dad_venue::{Candidate, Mode, Pool, Role, Venue, Walk};
use litesvm::types::TransactionResult;
use litesvm::LiteSVM;
use solana_address::Address;
use solana_instruction::Instruction;

use crate::bench::Bench;
use crate::case::{sha256, Case};
use crate::pairs::held_by;
use crate::proof::{holds, quote, request, swap};

/// **The variable that runs a new build in place of a proved one**:
/// `<program>=<sha256>`, several separated by commas. Every bench made
/// while it is set loads, for that program, the executable of that hash
/// from the programs' folder, held to it, whatever build the case names.
pub const UPGRADE: &str = "DAD_CONFORMANCE_UPGRADE";

/// **The variable that names a transcript**: a file every transaction a
/// bench sends is written down in, one line each ([`Seen`]), appended.
pub const TRANSCRIPT: &str = "DAD_CONFORMANCE_TRANSCRIPT";

/// The modules, each under the name of its folder in `venues/`, which is
/// what its cases' names start with and its proofs are named by.
pub fn modules() -> [(&'static str, &'static dyn Venue); 67] {
    [
        ("add-decimals", &dad_venue_add_decimals::MODULE),
        ("aldrin", &dad_venue_aldrin::MODULE),
        ("archer", &dad_venue_archer::MODULE),
        ("bankineco", &dad_venue_bankineco::MODULE),
        ("bonkswap", &dad_venue_bonkswap::MODULE),
        ("boop-fun", &dad_venue_boop_fun::MODULE),
        ("byreal", &dad_venue_byreal::MODULE),
        ("crema", &dad_venue_crema::MODULE),
        ("deriverse", &dad_venue_deriverse::MODULE),
        ("dexlab", &dad_venue_dexlab::MODULE),
        ("dlmm-pro", &dad_venue_dlmm_pro::MODULE),
        ("fluxbeam", &dad_venue_fluxbeam::MODULE),
        ("gavel", &dad_venue_gavel::MODULE),
        ("guacswap", &dad_venue_guacswap::MODULE),
        ("heaven", &dad_venue_heaven::MODULE),
        ("helium", &dad_venue_helium::MODULE),
        ("huma", &dad_venue_huma::MODULE),
        ("hylo-exchange", &dad_venue_hylo_exchange::MODULE),
        ("jup-earn", &dad_venue_jup_earn::MODULE),
        ("juplend", &dad_venue_juplend::MODULE),
        ("m-swap", &dad_venue_m_swap::MODULE),
        ("manifest", &dad_venue_manifest::MODULE),
        ("memefun", &dad_venue_memefun::MODULE),
        ("metadao", &dad_venue_metadao::MODULE),
        ("meteora-damm-v1", &dad_venue_meteora_damm_v1::MODULE),
        ("meteora-damm-v2", &dad_venue_meteora_damm_v2::MODULE),
        ("meteora-dbc", &dad_venue_meteora_dbc::MODULE),
        ("meteora-dlmm", &dad_venue_meteora_dlmm::MODULE),
        ("moonit", &dad_venue_moonit::MODULE),
        ("omnipair", &dad_venue_omnipair::MODULE),
        ("openbook-v2", &dad_venue_openbook_v2::MODULE),
        ("orca-v1", &dad_venue_orca_v1::MODULE),
        ("orca-v2", &dad_venue_orca_v2::MODULE),
        ("orca-whirlpool", &dad_venue_orca_whirlpool::MODULE),
        ("pancakeswap", &dad_venue_pancakeswap::MODULE),
        ("penguin", &dad_venue_penguin::MODULE),
        ("perena", &dad_venue_perena::MODULE),
        ("pumpfun", &dad_venue_pumpfun::MODULE),
        ("pumpswap", &dad_venue_pumpswap::MODULE),
        ("raydium-clmm", &dad_venue_raydium_clmm::MODULE),
        ("raydium-cpmm", &dad_venue_raydium_cpmm::MODULE),
        ("raydium-launchlab", &dad_venue_raydium_launchlab::MODULE),
        ("raydium-v4", &dad_venue_raydium_v4::MODULE),
        ("rise", &dad_venue_rise::MODULE),
        ("saber", &dad_venue_saber::MODULE),
        ("sanctum-infinity", &dad_venue_sanctum_infinity::MODULE),
        ("sanctum-multi", &dad_venue_sanctum_multi::MODULE),
        ("sanctum-single", &dad_venue_sanctum_single::MODULE),
        ("sanctum-sols", &dad_venue_sanctum_sols::MODULE),
        ("saros", &dad_venue_saros::MODULE),
        ("saros-dlmm", &dad_venue_saros_dlmm::MODULE),
        ("scale-amm", &dad_venue_scale_amm::MODULE),
        ("sendfun-amm", &dad_venue_sendfun_amm::MODULE),
        ("sendfun-launchpad", &dad_venue_sendfun_launchpad::MODULE),
        ("solayer", &dad_venue_solayer::MODULE),
        ("stabble-clmm", &dad_venue_stabble_clmm::MODULE),
        ("stabble-stable", &dad_venue_stabble_stable::MODULE),
        ("stabble-weighted", &dad_venue_stabble_weighted::MODULE),
        ("stableswap", &dad_venue_stableswap::MODULE),
        ("stake-pool", &dad_venue_stake_pool::MODULE),
        ("stepn", &dad_venue_stepn::MODULE),
        ("token-swap", &dad_venue_token_swap::MODULE),
        ("trends", &dad_venue_trends::MODULE),
        ("vault-liquid", &dad_venue_vault_liquid::MODULE),
        ("virtuals", &dad_venue_virtuals::MODULE),
        ("voltr", &dad_venue_voltr::MODULE),
        ("xorca", &dad_venue_xorca::MODULE),
    ]
}

/// **The modules that follow `program`**: those whose venue the router
/// holds to a build of it (`dad_verify::Subject::of_venue`), and every
/// module for a token program the router holds to its builds, which every
/// case runs.
pub fn following(program: &Address) -> Vec<(&'static str, &'static dyn Venue)> {
    let token = dad_verify::TOKEN_BUILDS
        .iter()
        .any(|build| build.program == *program);
    modules()
        .into_iter()
        .filter(|(_, venue)| {
            token
                || dad_verify::Subject::of_venue(venue.info())
                    .programs
                    .iter()
                    .any(|followed| followed.program == *program)
        })
        .collect()
}

/// **The builds the modules following `program` name**, by their hash:
/// a build among them needs no proof.
pub fn named(program: &Address) -> Vec<[u8; 32]> {
    let mut builds: Vec<[u8; 32]> = dad_verify::TOKEN_BUILDS
        .iter()
        .filter(|build| build.program == *program)
        .map(|build| build.sha256)
        .collect();
    for (_, venue) in modules() {
        for build in venue.info().proved {
            if build.program == *program && !builds.contains(&build.sha256) {
                builds.push(build.sha256);
            }
        }
    }
    builds
}

/// `<program>=<sha256>`, several separated by commas, read.
pub fn read_upgrades(text: &str) -> Result<Vec<(Address, [u8; 32])>, String> {
    let mut out = Vec::new();
    for item in text.split(',').map(str::trim).filter(|i| !i.is_empty()) {
        let (program, build) = item
            .split_once('=')
            .ok_or_else(|| format!("{UPGRADE}: `{item}` is not <program>=<sha256>"))?;
        let program: Address = program
            .trim()
            .parse()
            .map_err(|_| format!("{UPGRADE}: `{program}` is not an address"))?;
        let build = unhex(build.trim())
            .ok_or_else(|| format!("{UPGRADE}: `{build}` is not a SHA-256 in hexadecimal"))?;
        out.push((program, build));
    }
    Ok(out)
}

/// The builds [`UPGRADE`] runs, read once; a variable that does not read
/// stops the proof that reads it.
fn upgrades() -> &'static [(Address, [u8; 32])] {
    static UPGRADES: OnceLock<Vec<(Address, [u8; 32])>> = OnceLock::new();
    UPGRADES.get_or_init(|| match std::env::var(UPGRADE) {
        Ok(text) => read_upgrades(&text).unwrap_or_else(|why| panic!("{why}")),
        Err(_) => Vec::new(),
    })
}

/// The build [`UPGRADE`] runs for `program` in place of the case's.
pub fn upgraded(program: &Address) -> Option<[u8; 32]> {
    upgrades()
        .iter()
        .find(|(p, _)| p == program)
        .map(|(_, build)| *build)
}

/// **The executable `program/build.sh` makes of the repository's `swap`
/// source** (`program/build.txt`): its SHA-256. The recorded deploy's
/// case names another build, which the source no longer makes.
pub fn swap_source_build() -> [u8; 32] {
    let text = include_str!("../../program/build.txt");
    text.lines()
        .find_map(
            |line| match line.split_whitespace().collect::<Vec<_>>()[..] {
                ["swap", _, hash] => unhex(hash),
                _ => None,
            },
        )
        .expect("program/build.txt names the swap program's build")
}

/// **The executable a bench loads for `program` at `address`**: the
/// build [`UPGRADE`] names for it; else, for the `swap` program at any
/// address a case puts it, the build its source makes
/// ([`swap_source_build`]); else the case's. Each is held to its hash.
pub fn loaded(
    address: &Address,
    program: &crate::case::Program,
    programs: &Path,
) -> Result<Vec<u8>, String> {
    let source =
        (*address == Address::new_from_array(dad_wire::consts::PROGRAM_ID)).then(swap_source_build);
    match upgraded(address).or(source) {
        Some(build) => executable(programs, &build),
        None => program.executable(programs),
    }
}

/// **The executable of `build` in `programs`**, held to its hash.
pub fn executable(programs: &Path, build: &[u8; 32]) -> Result<Vec<u8>, String> {
    let path = programs.join(format!("{}.so", hex(build)));
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if sha256(&bytes) != *build {
        return Err(format!(
            "{}: not the executable of its name",
            path.display()
        ));
    }
    Ok(bytes)
}

/// A hash, as everybody writes it.
pub fn hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// A hash in hexadecimal, read.
pub fn unhex(text: &str) -> Option<[u8; 32]> {
    let digits = text.as_bytes();
    if digits.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        let pair = std::str::from_utf8(&digits[2 * i..2 * i + 2]).ok()?;
        *byte = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(out)
}

/// **A transaction by what it asks**: the payer and every instruction,
/// its program, its accounts as it names them and its data. Two runs of a
/// proof send the same transaction where they ask the same.
pub fn asked(payer: &Address, instructions: &[Instruction]) -> [u8; 32] {
    let mut bytes = payer.to_bytes().to_vec();
    for ix in instructions {
        bytes.extend_from_slice(ix.program_id.as_ref());
        bytes.extend_from_slice(&(ix.accounts.len() as u32).to_le_bytes());
        for meta in &ix.accounts {
            bytes.extend_from_slice(meta.pubkey.as_ref());
            bytes.push(u8::from(meta.is_signer) << 1 | u8::from(meta.is_writable));
        }
        bytes.extend_from_slice(&(ix.data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&ix.data);
    }
    sha256(&bytes)
}

/// **What a transaction did, as the router depends on it**: the
/// runtime's answer, every account it names after it (lamports, length,
/// bytes), and its events (what the programs logged as data or returned,
/// and every instruction they called, with its data). Not the compute,
/// which is held apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub asked: [u8; 32],
    pub did: [u8; 32],
    pub compute: u64,
    /// The runtime's answer: `ok`, or its error and the program's line.
    pub answer: String,
}

/// What `keys` hold on `svm`, and the events and answer of `sent`, as
/// [`Seen::did`] digests them.
fn did(
    keys: &[Address],
    svm: &LiteSVM,
    sent: &TransactionResult,
    answer: &Result<(), String>,
) -> [u8; 32] {
    let meta = match sent {
        Ok(meta) => meta,
        Err(failed) => &failed.meta,
    };
    let mut bytes = match answer {
        Ok(()) => b"ok".to_vec(),
        Err(why) => why.as_bytes().to_vec(),
    };
    for key in keys {
        bytes.extend_from_slice(key.as_ref());
        match svm.get_account(key) {
            Some(account) => {
                bytes.extend_from_slice(&account.lamports.to_le_bytes());
                bytes.extend_from_slice(&(account.data.len() as u64).to_le_bytes());
                bytes.extend_from_slice(account.owner.as_ref());
                bytes.extend_from_slice(&sha256(&account.data));
            }
            None => bytes.extend_from_slice(b"absent"),
        }
    }
    for line in &meta.logs {
        if line.starts_with("Program data: ") || line.starts_with("Program return: ") {
            bytes.extend_from_slice(line.as_bytes());
            bytes.push(b'\n');
        }
    }
    for called in meta.inner_instructions.iter().flatten() {
        let program = keys
            .get(usize::from(called.instruction.program_id_index))
            .copied()
            .unwrap_or_default();
        bytes.extend_from_slice(program.as_ref());
        bytes.extend_from_slice(&called.instruction.data);
    }
    bytes.extend_from_slice(meta.return_data.program_id.as_ref());
    bytes.extend_from_slice(&meta.return_data.data);
    sha256(&bytes)
}

/// **What a transaction the bench sent did**, [`Seen`].
pub fn seen(
    payer: &Address,
    instructions: &[Instruction],
    keys: &[Address],
    svm: &LiteSVM,
    sent: &TransactionResult,
    answer: &Result<(), String>,
) -> Seen {
    let compute = match sent {
        Ok(meta) => meta.compute_units_consumed,
        Err(failed) => failed.meta.compute_units_consumed,
    };
    Seen {
        asked: asked(payer, instructions),
        did: did(keys, svm, sent, answer),
        compute,
        answer: match answer {
            Ok(()) => "ok".to_string(),
            Err(why) => why.replace(['\t', '\n'], " "),
        },
    }
}

/// The transcript [`TRANSCRIPT`] names, opened once to append.
fn transcript() -> Option<&'static Mutex<std::fs::File>> {
    static FILE: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();
    FILE.get_or_init(|| {
        let path = std::env::var_os(TRANSCRIPT)?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap_or_else(|e| panic!("{}: {e}", Path::new(&path).display()));
        Some(Mutex::new(file))
    })
    .as_ref()
}

/// **A transaction of the bench written down**, where [`TRANSCRIPT`] names
/// a file: one line, its [`Seen`] and the thread (the proof) that sent it.
pub(crate) fn write_down(
    payer: &Address,
    instructions: &[Instruction],
    keys: &[Address],
    svm: &LiteSVM,
    sent: &TransactionResult,
    answer: &Result<(), String>,
) {
    let Some(file) = transcript() else {
        return;
    };
    let seen = seen(payer, instructions, keys, svm, sent, answer);
    let thread = std::thread::current();
    let line = format!(
        "{}\t{}\t{}\t{}\t{}\n",
        hex(&seen.asked),
        hex(&seen.did),
        seen.compute,
        thread.name().unwrap_or("-"),
        seen.answer
    );
    let mut file = file.lock().unwrap_or_else(|e| e.into_inner());
    file.write_all(line.as_bytes())
        .unwrap_or_else(|e| panic!("the transcript: {e}"));
}

/// **A line of a transcript.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub seen: Seen,
    /// The thread that sent it: the proof, by its name.
    pub thread: String,
}

/// **A transcript, read**: its lines, in their order.
pub fn read_transcript(text: &str) -> Result<Vec<Line>, String> {
    text.lines()
        .enumerate()
        .map(|(at, line)| {
            let fields: Vec<&str> = line.splitn(5, '\t').collect();
            let [asked, did, compute, thread, answer] = fields.as_slice() else {
                return Err(format!("line {}: not a transcript's", at + 1));
            };
            let bad = || format!("line {}: not a transcript's", at + 1);
            Ok(Line {
                seen: Seen {
                    asked: unhex(asked).ok_or_else(bad)?,
                    did: unhex(did).ok_or_else(bad)?,
                    compute: compute.parse().map_err(|_| bad())?,
                    answer: answer.to_string(),
                },
                thread: thread.to_string(),
            })
        })
        .collect()
}

/// **A transaction the two builds did not do alike**: what it asked, the
/// proof that sent it, and what each build did each time it was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Differing {
    pub what: String,
    pub old: Vec<String>,
    pub new: Vec<String>,
}

/// **Two runs compared**: how many transactions each sent and how many
/// asks they had in common, those that differ, and the compute.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Compared {
    pub old: usize,
    pub new: usize,
    /// The asks both runs sent, each counted once.
    pub asks: usize,
    /// The first that differ, in the order the proved build's run sent
    /// them, and how many differ in all.
    pub differing: Vec<Differing>,
    pub differences: usize,
    /// Transactions done alike whose compute is not the same, and the
    /// most it moved by, either way.
    pub compute_moved: usize,
    pub most_moved: u64,
}

/// A transcript's lines by their ask, and the asks in the order they
/// were first sent.
type Asks<'a> = BTreeMap<[u8; 32], Vec<&'a Line>>;

fn group(lines: &[Line]) -> (Asks<'_>, Vec<[u8; 32]>) {
    let mut asks: Asks<'_> = BTreeMap::new();
    let mut order = Vec::new();
    for line in lines {
        let sent = asks.entry(line.seen.asked).or_default();
        if sent.is_empty() {
            order.push(line.seen.asked);
        }
        sent.push(line);
    }
    (asks, order)
}

/// How many differing transactions a comparison keeps to name.
pub const FIRST: usize = 5;

/// **Two transcripts compared, ask by ask**: each ask (a transaction by
/// what it asks) sent the same times by both runs, and done alike each
/// time, whatever the order the proofs' threads sent them in. An ask
/// one run sent and the other did not is a difference: the runs parted
/// before it.
pub fn compare(old: &[Line], new: &[Line]) -> Compared {
    let (olds, mut order) = group(old);
    let (news, new_order) = group(new);
    order.extend(new_order.into_iter().filter(|ask| !olds.contains_key(ask)));
    let mut out = Compared {
        old: old.len(),
        new: new.len(),
        ..Compared::default()
    };
    let words = |lines: &[&Line]| -> Vec<String> {
        lines
            .iter()
            .map(|l| format!("{} ({} units)", l.seen.answer, l.seen.compute))
            .collect()
    };
    for ask in order {
        let (a, b) = (
            olds.get(&ask).map_or(&[][..], Vec::as_slice),
            news.get(&ask).map_or(&[][..], Vec::as_slice),
        );
        let done = |lines: &[&Line]| -> Vec<([u8; 32], u64)> {
            let mut d: Vec<_> = lines.iter().map(|l| (l.seen.did, l.seen.compute)).collect();
            d.sort();
            d
        };
        let (da, db) = (done(a), done(b));
        let alike = da.len() == db.len() && da.iter().zip(&db).all(|(x, y)| x.0 == y.0);
        if !a.is_empty() && !b.is_empty() {
            out.asks += 1;
        }
        if !alike {
            out.differences += 1;
            if out.differing.len() < FIRST {
                let thread = a.first().or(b.first()).map_or("-", |l| l.thread.as_str());
                out.differing.push(Differing {
                    what: format!("{} in {thread}", hex(&ask)),
                    old: words(a),
                    new: words(b),
                });
            }
            continue;
        }
        for (x, y) in da.iter().zip(&db) {
            if x.1 != y.1 {
                out.compute_moved += 1;
                out.most_moved = out.most_moved.max(x.1.abs_diff(y.1));
            }
        }
    }
    out
}

/// **What [`trades`] ran**, counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    pub cases: usize,
    pub pools: usize,
    /// The trades the module priced and built, each sent on both builds.
    pub trades: usize,
    /// Of them, those the proved build refused, and the new one alike.
    pub refused: usize,
    /// The amounts the module prices no trade of, or builds no leg for:
    /// nothing of either build is asked.
    pub not_traded: usize,
    /// Trades done alike whose compute is not the same, and the most it
    /// moved by, either way.
    pub compute_moved: usize,
    pub most_moved: u64,
    /// The trades that differ, the first named.
    pub differing: Vec<String>,
    pub differences: usize,
}

impl Tally {
    fn differs(&mut self, what: String) {
        self.differences += 1;
        if self.differing.len() < FIRST {
            self.differing.push(what);
        }
    }

    /// Two tallies as one.
    pub fn add(&mut self, other: &Tally) {
        self.cases += other.cases;
        self.pools += other.pools;
        self.trades += other.trades;
        self.refused += other.refused;
        self.not_traded += other.not_traded;
        self.compute_moved += other.compute_moved;
        self.most_moved = self.most_moved.max(other.most_moved);
        for what in &other.differing {
            if self.differing.len() < FIRST {
                self.differing.push(what.clone());
            }
        }
        self.differences += other.differences;
    }
}

/// The amounts of the ladder [`trades`] asks every pool for, each way and
/// in each mode, beside its draw: the recording's.
pub const LADDER: [u64; 8] = [
    1,
    1_000,
    100_000,
    10_000_000,
    1_000_000_000,
    20_000_000_000,
    500_000_000_000,
    10_000_000_000_000,
];

/// How many amounts [`trades`] draws for each pool, way and mode.
pub const DRAWN: usize = 8;

/// splitmix64: a draw that is the same at every run.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// An amount drawn by its length in bits, 1 to 64.
fn drawn(state: &mut u64) -> u64 {
    let bits = 1 + next(state) % 64;
    (next(state) >> (64 - bits)).max(1)
}

/// **What a pool of a case is recorded by**: its address where the module
/// opens it from that, else the mint whose pool it is, as [`pools`] opens
/// it (a Pump.fun curve names no mint: it opens from its mint only).
pub fn recorded_by(venue: &dyn Venue, case: &Case, bench: &Bench, pool: &Address) -> Address {
    // A pair after an account's first is found from its base's mint.
    if let [Candidate { pair: 1.., .. }] = held_by(venue, case, pool)[..] {
        if let Ok([opened]) = pools(venue, case, bench).as_deref() {
            return opened.pair().base.mint;
        }
    }
    if venue
        .open(&Candidate::account(*pool), &bench.chain())
        .is_ok()
    {
        return *pool;
    }
    case.accounts
        .keys()
        .find(|mint| venue.derive(mint).iter().any(|c| c.pool == *pool))
        .copied()
        .unwrap_or(*pool)
}

/// **Every case of `cases` that runs `program`, recorded again** through
/// `source` into `into`, a folder a case, from its first pool (by what
/// [`recorded_by`] says) with every other address it read, held or
/// absent; a case already there is kept. The fresh cases of the proof.
pub fn record_again(
    source: &dyn crate::local::Source,
    venue: &dyn Venue,
    cases: &[(String, Case)],
    program: &Address,
    into: &Path,
    programs: &Path,
) -> Result<(), String> {
    for (name, case) in cases {
        if !case.programs.contains_key(program) || into.join(name).is_dir() {
            continue;
        }
        let bench = Bench::new(case, programs)?;
        let Some(pool) = pools(venue, case, &bench)?.first().map(|p| p.key()) else {
            continue;
        };
        let by = recorded_by(venue, case, &bench, &pool);
        // Every address the case read, the ones the chain had none at
        // among them: a proof reads those too.
        let also: Vec<String> = case
            .accounts
            .keys()
            .chain(&case.absent)
            .filter(|key| **key != by)
            .map(Address::to_string)
            .collect();
        crate::record::record(
            source,
            venue.info().name,
            &by.to_string(),
            &also,
            &into.join(name),
            programs,
        )
        .map_err(|why| format!("{name}: {why}"))?;
    }
    Ok(())
}

/// **The pools of a case**: every account the module calls a pool,
/// opened from its address, or from the mint whose pool it is where the
/// account does not name its mint, and a pool for each pair the case holds
/// of an account that trades several; `Err` names one that does not open.
pub fn pools(venue: &dyn Venue, case: &Case, bench: &Bench) -> Result<Vec<Arc<dyn Pool>>, String> {
    let info = venue.info();
    let mut found = Vec::new();
    for (key, account) in &case.accounts {
        if info.role(&account.owner, &account.data) != Some(Role::Pool) {
            continue;
        }
        let from_a_mint = case
            .accounts
            .keys()
            .flat_map(|mint| venue.derive(mint))
            .filter(|candidate| candidate.pool == *key);
        let held = held_by(venue, case, key);
        // An account of several pairs, none of them of the case: read for
        // another pool's swaps.
        if held.is_empty() {
            continue;
        }
        let before = found.len();
        found.extend(
            held.into_iter()
                .filter_map(|candidate| venue.open(&candidate, &bench.chain()).ok()),
        );
        if found.len() == before {
            let pool = { from_a_mint }
                .find_map(|candidate| venue.open(&candidate, &bench.chain()).ok())
                .ok_or_else(|| format!("{key}: a pool the module does not open"))?;
            found.push(pool);
        }
    }
    Ok(found)
}

/// What a bench holds after a swap, of the accounts it named: the
/// differential's half of [`Seen`] for a trade [`trades`] ran.
fn after(bench: &Bench, outcome: &crate::bench::Outcome) -> [u8; 32] {
    let mut bytes = Vec::new();
    for key in outcome.lamports.keys() {
        bytes.extend_from_slice(key.as_ref());
        match bench.account(key) {
            Some(account) => {
                bytes.extend_from_slice(&account.lamports.to_le_bytes());
                bytes.extend_from_slice(&(account.data.len() as u64).to_le_bytes());
                bytes.extend_from_slice(account.owner.as_ref());
                bytes.extend_from_slice(&sha256(&account.data));
            }
            None => bytes.extend_from_slice(b"absent"),
        }
    }
    for line in &outcome.logs {
        if line.starts_with("Program data: ") || line.starts_with("Program return: ") {
            bytes.extend_from_slice(line.as_bytes());
        }
    }
    for (program, data) in &outcome.inner {
        bytes.extend_from_slice(program.as_ref());
        bytes.extend_from_slice(data);
    }
    sha256(&bytes)
}

/// **The trades of the differential on one case**, the proved build on
/// `old` and the new one on `new`, two benches of the same state: every
/// pool, each way and in each mode the module builds, at the amounts of
/// [`LADDER`] and [`DRAWN`] more drawn from `seed`. Each trade the module
/// prices and builds on the proved build's chain is sent on a copy of
/// each bench; the two must answer alike, leave every account they named
/// alike and say the same events, and where the proved build's swap is
/// held to everything a swap is held to ([`holds`], and the output it
/// pays the quote's), so is the new one's: its compute among it, against
/// what the module declares.
pub fn trades(
    venue: &dyn Venue,
    name: &str,
    case: &Case,
    old: &Bench,
    new: &Bench,
    seed: u64,
    tally: &mut Tally,
) {
    tally.cases += 1;
    let pools = match pools(venue, case, old) {
        Ok(pools) => pools,
        Err(why) => {
            tally.differs(format!("{name}: {why}"));
            return;
        }
    };
    let mut state = seed;
    for pool in pools {
        tally.pools += 1;
        let pair = pool.pair();
        for (input, mode) in [
            (pair.quote.mint, Mode::ExactIn),
            (pair.base.mint, Mode::ExactIn),
            (pair.quote.mint, Mode::ExactOut),
            (pair.base.mint, Mode::ExactOut),
        ] {
            if mode == Mode::ExactOut && !pool.quotes_exact_out(&input) {
                continue;
            }
            let mut amounts = LADDER.to_vec();
            amounts.extend((0..DRAWN).map(|_| drawn(&mut state)));
            for amount in amounts {
                let what = format!("{name}: {amount} of {input}, {mode:?}");
                let Ok(quoted) = quote(old, &*pool, &input, amount, mode, Walk::WIDEST) else {
                    tally.not_traded += 1;
                    continue;
                };
                let (amount_in, least, pays) = match mode {
                    Mode::ExactIn => (amount, quoted.amount.saturating_sub(1), quoted.amount),
                    Mode::ExactOut => (quoted.amount, amount, amount),
                };
                let mut req = request(old, &*pool, &input, amount_in, least, mode);
                req.walk_steps = quoted.walk_steps;
                let (mut a, mut b) = (old.clone(), new.clone());
                let (Ok(sa), Ok(sb)) = (swap(&mut a, &*pool, &req), swap(&mut b, &*pool, &req))
                else {
                    tally.not_traded += 1;
                    continue;
                };
                tally.trades += 1;
                match (&sa.outcome, &sb.outcome) {
                    (Err(x), Err(y)) if x == y => {
                        tally.refused += 1;
                        continue;
                    }
                    (Ok(x), Ok(y)) if after(&a, x) == after(&b, y) => {
                        if x.compute_units != y.compute_units {
                            tally.compute_moved += 1;
                            tally.most_moved = tally
                                .most_moved
                                .max(x.compute_units.abs_diff(y.compute_units));
                        }
                    }
                    (x, y) => {
                        let word = |o: &Result<crate::bench::Outcome, String>| match o {
                            Ok(o) => format!("ran, {} units", o.compute_units),
                            Err(why) => why.clone(),
                        };
                        tally.differs(format!(
                            "{what}: the proved build {}; the new one {}",
                            word(x),
                            word(y)
                        ));
                        continue;
                    }
                }
                let held = |bench: &Bench, sent: crate::proof::Sent| -> Result<(), String> {
                    let output = pair.side(&req.output).expect("a mint of the pool");
                    let ran = sent.ran()?;
                    holds(bench, case, &*pool, &req, &ran, (req.amount_in, pays))?;
                    if !output.native
                        && ran.outcome.token_delta(&ran.leg.destination) != i128::from(pays)
                    {
                        return Err("the output is not the quote's".into());
                    }
                    Ok(())
                };
                if held(&a, sa).is_ok() {
                    if let Err(why) = held(&b, sb) {
                        tally.differs(format!("{what}: the new build is not held: {why}"));
                    }
                }
            }
        }
    }
}

/// **A case with `program` deployed again at `slot` with `build`**: what
/// a case recorded on that build names, for a chain that holds it.
pub fn redeployed(case: &Case, program: &Address, build: &[u8; 32], len: usize, slot: u64) -> Case {
    let mut case = case.clone();
    if let Some(named) = case.programs.get_mut(program) {
        named.sha256 = *build;
        named.len = len;
        named.deployed_slot = slot;
    }
    if case.slot < slot {
        case.slot = slot;
        case.clock.slot = slot;
    }
    case
}

/// **The bench of `case` with `executable` deployed in `program`'s place**
/// at the bench's slot: the new build's chain.
pub fn upgrade(
    bench: &Bench,
    case: &Case,
    program: &Address,
    executable: &[u8],
) -> Result<Bench, String> {
    let loader = case
        .programs
        .get(program)
        .map(|named| named.loader)
        .ok_or_else(|| format!("the case does not run {program}"))?;
    let mut new = bench.clone();
    new.svm
        .add_program_with_loader(*program, executable, loader)
        .map_err(|e| format!("{program}: {e:?}"))?;
    Ok(new)
}

/// **The verdict**, and what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing differs anywhere, and every proof passes.
    Equivalent,
    /// Something differs, or a proof fails: the first named.
    Differs(Vec<String>),
    /// A part of the proof was not run: which.
    Undecided(Vec<String>),
}

/// **What the tool prints for an `equivalent` build**: the line of the
/// module's `Info::proved`, the counts for the release's commit, and the
/// line a running router's file of accepted builds takes.
pub fn equivalent_lines(program: &Address, build: &[u8; 32], slot: u64, counts: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "verdict: equivalent");
    let _ = writeln!(
        out,
        "proved: ProgramBuild::new(Address::from_str_const(\"{program}\"), \"{}\", {}),",
        hex(build),
        grouped(slot)
    );
    let _ = writeln!(out, "compared: {counts}");
    let _ = writeln!(out, "accept: {}", hex(build));
    out
}

/// A number in groups of three digits, as the modules write a slot.
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('_');
        }
        out.push(c);
    }
    out
}

/// **Bytes of an executable no loader reads**: the first run of them
/// outside the ELF's header, its tables, every section that holds bytes
/// and every segment it loads; `None` where there is none.
pub fn unread_bytes(code: &[u8]) -> Option<std::ops::Range<usize>> {
    let word = |at: usize, n: usize| -> Option<u64> {
        let bytes = code.get(at..at + n)?;
        Some(
            bytes
                .iter()
                .rev()
                .fold(0u64, |acc, b| acc << 8 | u64::from(*b)),
        )
    };
    let (phoff, phsize, phnum) = (word(0x20, 8)?, word(0x36, 2)?, word(0x38, 2)?);
    let (shoff, shsize, shnum) = (word(0x28, 8)?, word(0x3a, 2)?, word(0x3c, 2)?);
    let mut read: Vec<(u64, u64)> = vec![
        (0, 0x40),
        (phoff, phoff + phsize * phnum),
        (shoff, shoff + shsize * shnum),
    ];
    for i in 0..phnum {
        let at = usize::try_from(phoff + i * phsize).ok()?;
        if word(at, 4)? == 1 {
            let (offset, size) = (word(at + 8, 8)?, word(at + 32, 8)?);
            read.push((offset, offset + size));
        }
    }
    for i in 1..shnum {
        let at = usize::try_from(shoff + i * shsize).ok()?;
        // A section of no bytes in the file (8) holds nothing to read.
        if word(at + 4, 4)? != 8 {
            let (offset, size) = (word(at + 24, 8)?, word(at + 32, 8)?);
            read.push((offset, offset + size));
        }
    }
    read.sort_unstable();
    let mut end = 0u64;
    for (from, to) in read {
        if from > end {
            return Some(usize::try_from(end).ok()?..usize::try_from(from).ok()?);
        }
        end = end.max(to);
    }
    None
}

/// **A copy of `code` with the bytes no loader reads written with
/// `fill`**: another hash, the same program, as a build made again with
/// another padding would be.
pub fn rebuilt(code: &[u8], fill: u8) -> Option<Vec<u8>> {
    let unread = unread_bytes(code)?;
    let mut copy = code.to_vec();
    copy[unread].fill(fill);
    Some(copy)
}

/// **A part of the proof**, run on its own and its word kept in the work
/// folder: a runner runs them all at once, a machine shared with others
/// one at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// [`trades`] on every recorded case of a module.
    Trades(&'static str),
    /// A file of proofs run on both builds, their transcripts compared.
    Proofs(String),
    /// A module's cases recorded again at a fresh slot, on the new build,
    /// and [`trades`] on them.
    Fresh(&'static str),
}

impl Piece {
    /// Its name, as the tool is asked for it and its word is kept by.
    pub fn name(&self) -> String {
        match self {
            Piece::Trades(module) => format!("trades:{module}"),
            Piece::Proofs(test) => format!("proofs:{test}"),
            Piece::Fresh(module) => format!("fresh:{module}"),
        }
    }
}

/// **The proofs of every venue's leg inside a route**, called by the
/// `swap` program as the router builds it: a build that answers otherwise
/// when another program calls it is met there, not on a leg sent alone.
pub const ROUTE_PROOFS: &str = "route_legs";

/// **The pieces of the proof of a new build of `program`**: for each
/// module that follows it, its trades, its own proofs and its decoder's
/// where it has them (files of `tests`), and its fresh cases; and the
/// route proofs, every venue's leg inside a route ([`ROUTE_PROOFS`]); and
/// the compute proof, which holds every module's swaps; and, for a token
/// program, the token proofs. None for a program no module follows:
/// nothing would run it, and no verdict is given.
pub fn pieces(program: &Address, tests: &Path) -> Vec<Piece> {
    let following = following(program);
    if following.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut proofs = Vec::new();
    for (module, _) in &following {
        out.push(Piece::Trades(module));
        let file = module.replace('-', "_");
        for test in [file.clone(), format!("decode_{file}")] {
            if tests.join(format!("{test}.rs")).is_file() {
                proofs.push(test);
            }
        }
    }
    proofs.push(ROUTE_PROOFS.to_string());
    proofs.push("compute".to_string());
    if dad_verify::TOKEN_BUILDS
        .iter()
        .any(|b| b.program == *program)
    {
        proofs.push("token".to_string());
    }
    out.extend(proofs.into_iter().map(Piece::Proofs));
    out.extend(following.into_iter().map(|(m, _)| Piece::Fresh(m)));
    out
}

/// **What a piece said**: whether everything it compared was done alike
/// and every proof passed, its counts, and the first differences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub alike: bool,
    pub counts: String,
    pub first: Vec<String>,
}

impl Said {
    /// As it is kept: `alike` or `differs` and the counts, then a
    /// difference a line.
    pub fn write(&self) -> String {
        let mut out = format!(
            "{} {}\n",
            if self.alike { "alike" } else { "differs" },
            self.counts
        );
        for line in &self.first {
            out.push_str(&line.replace('\n', " "));
            out.push('\n');
        }
        out
    }

    /// Read back; `None` for what is not one.
    pub fn read(text: &str) -> Option<Said> {
        let mut lines = text.lines();
        let (word, counts) = lines.next()?.split_once(' ')?;
        let alike = match word {
            "alike" => true,
            "differs" => false,
            _ => return None,
        };
        Some(Said {
            alike,
            counts: counts.to_string(),
            first: lines.map(str::to_string).collect(),
        })
    }

    /// What [`trades`] counted.
    pub fn of_tally(tally: &Tally) -> Said {
        Said {
            alike: tally.differences == 0 && tally.trades > 0,
            counts: format!(
                "{} trades on {} cases and {} pools, {} refused alike by both builds, {} amounts \
                 not traded; compute moved on {} by at most {} units; {} differ",
                tally.trades,
                tally.cases,
                tally.pools,
                tally.refused,
                tally.not_traded,
                tally.compute_moved,
                tally.most_moved,
                tally.differences
            ),
            first: tally.differing.clone(),
        }
    }

    /// What two runs of a file of proofs came to: each passed or not, and
    /// their transcripts compared.
    pub fn of_proofs(test: &str, old_passed: bool, new_passed: bool, c: &Compared) -> Said {
        let mut first = Vec::new();
        if !old_passed {
            first.push(format!(
                "{test}: the proofs fail on the builds the cases name: nothing is proved"
            ));
        }
        if !new_passed {
            first.push(format!("{test}: the proofs fail on the new build"));
        }
        for d in &c.differing {
            first.push(format!(
                "{test}: {}: the proved build {:?}; the new one {:?}",
                d.what, d.old, d.new
            ));
        }
        Said {
            alike: old_passed && new_passed && c.differences == 0 && c.old > 0,
            counts: format!(
                "{test}: {} transactions on the proved build and {} on the new one, {} asks; \
                 compute moved on {} by at most {} units; {} differ",
                c.old, c.new, c.asks, c.compute_moved, c.most_moved, c.differences
            ),
            first,
        }
    }
}

/// **The verdict of the pieces' words**: `differs` where one differs,
/// with its first differences; `undecided` where one was not run, naming
/// it, or where there is none; `equivalent` otherwise.
pub fn verdict(said: &[(String, Option<Said>)]) -> Verdict {
    if said.is_empty() {
        // Nothing ran the build: nothing is proved of it.
        return Verdict::Undecided(Vec::new());
    }
    let differing: Vec<String> = said
        .iter()
        .filter_map(|(name, s)| s.as_ref().filter(|s| !s.alike).map(|s| (name, s)))
        .flat_map(|(name, s)| {
            let mut lines = vec![format!("{name}: {}", s.counts)];
            lines.extend(s.first.iter().take(FIRST).cloned());
            lines
        })
        .collect();
    if !differing.is_empty() {
        return Verdict::Differs(differing);
    }
    let missing: Vec<String> = said
        .iter()
        .filter(|(_, s)| s.is_none())
        .map(|(name, _)| name.clone())
        .collect();
    if !missing.is_empty() {
        return Verdict::Undecided(missing);
    }
    Verdict::Equivalent
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(asked: u8, did: u8, compute: u64) -> Line {
        Line {
            seen: Seen {
                asked: [asked; 32],
                did: [did; 32],
                compute,
                answer: "ok".into(),
            },
            thread: "a_proof".into(),
        }
    }

    /// **Two transcripts are compared ask by ask, whatever the order**:
    /// the same asks done alike in another order are alike, the compute
    /// apart; an ask done otherwise, sent once more, or sent by one run
    /// alone each differ, named in the proved build's order (red: a
    /// comparison line by line, or one that counts the compute in).
    #[test]
    fn two_transcripts_are_compared_ask_by_ask() {
        let old = [line(1, 10, 100), line(2, 20, 200), line(1, 11, 100)];
        let new = [line(1, 11, 100), line(2, 20, 207), line(1, 10, 100)];
        let c = compare(&old, &new);
        assert_eq!((c.old, c.new, c.asks, c.differences), (3, 3, 2, 0));
        assert_eq!((c.compute_moved, c.most_moved), (1, 7));
        let new = [
            line(1, 10, 100),
            line(2, 21, 200),
            line(1, 11, 100),
            line(3, 30, 1),
        ];
        let c = compare(&old, &new);
        assert_eq!(c.differences, 2);
        assert_eq!(c.differing[0].what, format!("{} in a_proof", hex(&[2; 32])));
        assert_eq!(c.differing[1].old, Vec::<String>::new());
        let fewer = compare(&old, &old[..2]);
        assert_eq!(fewer.differences, 1);
        assert_eq!(compare(&old, &old).differences, 0);
    }

    /// A transcript is read back as it is written, and what is not one is
    /// refused, named by its line.
    #[test]
    fn a_transcript_reads_back_as_it_is_written() {
        let text = format!(
            "{}\t{}\t5\tproof_one\tInstructionError(1, Custom(6)) | Program x failed: y\n",
            hex(&[1; 32]),
            hex(&[2; 32])
        );
        let lines = read_transcript(&text).unwrap();
        assert_eq!(lines[0].seen.compute, 5);
        assert_eq!(lines[0].thread, "proof_one");
        assert!(lines[0].seen.answer.starts_with("InstructionError(1"));
        assert_eq!(
            read_transcript("x\ty\n").unwrap_err(),
            "line 1: not a transcript's"
        );
    }

    /// The variable of a new build reads one or several, and refuses what
    /// is not one.
    #[test]
    fn the_variable_of_a_new_build_reads() {
        let program = "MoonCVVNZFSYkqNXP6bxHLPL6QQJiMagDL3qcqUQTrG";
        let read = read_upgrades(&format!("{program}={}", hex(&[7; 32]))).unwrap();
        assert_eq!(read, [(program.parse().unwrap(), [7; 32])]);
        assert!(read_upgrades("x=y").is_err());
        assert!(read_upgrades(program).is_err());
        assert_eq!(read_upgrades("").unwrap(), []);
    }

    /// The lines of an `equivalent` build: the build for the module's
    /// list, at its slot as the modules write it, and the accept line.
    #[test]
    fn an_equivalent_build_prints_its_build_line_and_its_accept_line() {
        let program: Address = "MoonCVVNZFSYkqNXP6bxHLPL6QQJiMagDL3qcqUQTrG"
            .parse()
            .unwrap();
        let text = equivalent_lines(&program, &[0xab; 32], 474_715_515, "1 trade");
        assert!(text.contains(&format!(
            "ProgramBuild::new(Address::from_str_const(\"{program}\"), \"{}\", 474_715_515),",
            "ab".repeat(32)
        )));
        assert!(text.ends_with(&format!("accept: {}\n", "ab".repeat(32))));
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(1_000), "1_000");
    }

    /// **The verdict**: one piece that differs makes it `differs`, naming
    /// the piece and its first differences; one not run, `undecided`; all
    /// done alike, `equivalent`. A piece's word is read back as it is kept
    /// (red: a piece not run taken for one done alike).
    #[test]
    fn the_verdict_is_the_pieces_words() {
        let alike = Said {
            alike: true,
            counts: "3 trades".into(),
            first: Vec::new(),
        };
        let differs = Said {
            alike: false,
            counts: "2 trades".into(),
            first: vec!["a trade".into()],
        };
        assert_eq!(Said::read(&differs.write()), Some(differs.clone()));
        assert_eq!(Said::read("maybe 3"), None);
        let named = |s: Option<&Said>| ("trades:moonit".to_string(), s.cloned());
        assert_eq!(verdict(&[named(Some(&alike))]), Verdict::Equivalent);
        assert_eq!(
            verdict(&[named(Some(&alike)), named(None)]),
            Verdict::Undecided(vec!["trades:moonit".into()])
        );
        assert_eq!(
            verdict(&[named(None), named(Some(&differs))]),
            Verdict::Differs(vec!["trades:moonit: 2 trades".into(), "a trade".into()])
        );
        // Nothing traded is nothing proved.
        assert!(!Said::of_tally(&Tally::default()).alike);
        let none = Compared::default();
        assert!(!Said::of_proofs("moonit", true, true, &none).alike);
    }

    /// **Every program a module follows is proved inside a route**: its
    /// pieces hold the route proofs, which run each venue's leg called by
    /// the `swap` program (red: every leg run alone at the top of its
    /// transaction).
    #[test]
    fn every_followed_program_is_proved_inside_a_route() {
        let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        assert!(tests.join(format!("{ROUTE_PROOFS}.rs")).is_file());
        let token = dad_verify::TOKEN_BUILDS.iter().map(|b| b.program);
        let venues = modules().into_iter().flat_map(|(_, venue)| {
            dad_verify::Subject::of_venue(venue.info())
                .programs
                .into_iter()
                .map(|followed| followed.program)
        });
        for program in token.chain(venues) {
            assert!(
                pieces(&program, &tests).contains(&Piece::Proofs(ROUTE_PROOFS.into())),
                "{program}"
            );
        }
    }

    /// **A program no module follows has no piece**, and so no verdict
    /// (red: the compute proof alone, which never runs it, alike on both
    /// builds and the build `equivalent`).
    #[test]
    fn a_program_no_module_follows_has_no_piece() {
        let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let nobody = Address::new_from_array([7; 32]);
        assert!(following(&nobody).is_empty());
        assert_eq!(pieces(&nobody, &tests), []);
        assert!(!matches!(verdict(&[]), Verdict::Equivalent));
    }

    /// The pieces of a venue's program are its module's; a token
    /// program's are every module's, and the token proofs.
    #[test]
    fn the_pieces_are_those_of_the_modules_following_the_program() {
        let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let moonit = dad_venue_moonit::MODULE.info().program;
        let names: Vec<String> = pieces(&moonit, &tests).iter().map(Piece::name).collect();
        assert_eq!(
            names,
            [
                "trades:moonit",
                "proofs:moonit",
                "proofs:decode_moonit",
                "proofs:route_legs",
                "proofs:compute",
                "fresh:moonit"
            ]
        );
        let token = dad_verify::TOKEN_BUILDS[1].program;
        let all = pieces(&token, &tests);
        assert_eq!(
            all.iter().filter(|p| matches!(p, Piece::Trades(_))).count(),
            modules().len()
        );
        assert!(all.contains(&Piece::Proofs("token".into())));
        assert!(all.contains(&Piece::Proofs("decode_pumpfun".into())));
    }
}
