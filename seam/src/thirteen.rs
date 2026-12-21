//! **Venue number 13: a made-up venue that lives outside the repository's
//! crates**, as a module of a build of its own would.
//!
//! Its pools are priced at a rate another program writes: each pool's
//! account names its two mints, the vault of each, the account of that
//! other program it reads its rate from, and its fee. The rate is what
//! the venue's swaps did as they landed, kept by the other program
//! (`Kind::Observed`): one atom of the base is worth `num / den` atoms of
//! the quote. Nothing here is a protocol; the made-up program does what
//! this module says:
//!
//! - a swap of `a` keeps a fee of `⌈a · bps / 10⁴⌉` of it, and the rest
//!   is paid at the rate, rounded down: a sale sends
//!   `⌊(a − fee) · num / den⌋` of the quote, a buy `⌊(a − fee) · den /
//!   num⌋` of the base; no more than the output's vault holds;
//! - it has no instruction that pins its output: an exact-out quote is
//!   the caller's search on exact-in quotes;
//! - it pays any wallet's token account.
//!
//! The module watches the venue's pools and the accounts of the other
//! program, and its [`Tap`] watches the transactions that name the
//! venue's program: what the tap keeps is a part of the router's ledger
//! of bytes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use dad_budget::{PartReport, Tier};
use dad_router::Tap;
use dad_source::{AccountWrite, TxSeen};
use dad_token::address::TOKEN_PROGRAM;
use dad_token::{account as token_account, pda};
use dad_venue::row::{MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    AccountMeta, Accounts, Address, Candidate, Clock, Decline, FloorRule, Image, Info, Instruction,
    Inverse, Kind, Leg, LegReq, Mode, Named, Pair, PinsOutput, Pool, Query, Quoted, Refusal, Role,
    Row, Scan, Side, SignerBound, TokenAccount, Venue, VenueId, Walk, Watch, Words,
};

/// The venue's program.
pub const PROGRAM: Address = Address::new_from_array(*b"seam: the program of venue 13 ..");
/// The program that writes the rates the venue's pools read.
pub const RATES_PROGRAM: Address = Address::new_from_array(*b"seam: the program of the rates..");

/// The first bytes of a pool's account, and its length.
const POOL_TAG: [u8; 8] = *b"seam13po";
pub const POOL_LEN: usize = 8 + 5 * 32 + 2;
/// Where a pool's account keeps its two mints: what a scan reads.
const BASE_AT: usize = 8;
const QUOTE_AT: usize = 40;

/// The first bytes of a rate's account, and its length.
const RATE_TAG: [u8; 8] = *b"seam13px";
pub const RATE_LEN: usize = 8 + 8 + 8;

/// The swap's tag, and where its amount and its minimum are.
const SWAP: u8 = 13;
const DATA_LEN: u16 = 17;
const AMOUNT_AT: u16 = 1;
const LIMIT_AT: u16 = 9;
const COMPUTE_UNITS: u32 = 25_000;

const BPS: u128 = 10_000;

static WATCH: [Watch; 2] = [
    Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &POOL_TAG,
        len: Some(POOL_LEN),
    },
    // An account of another program: the rate a pool reads.
    Watch {
        owner: RATES_PROGRAM,
        role: Role::Other,
        prefix: &RATE_TAG,
        len: Some(RATE_LEN),
    },
];

/// The venue's descriptor, at the number given.
const fn info(id: u16) -> Info {
    Info {
        id: VenueId(id),
        name: "SeamThirteen",
        label: "Seam Thirteen",
        aliases: &["seam-13"],
        program: PROGRAM,
        image: Image::Upgradeable(120_000),
        also_loads: &[],
        kind: Kind::Observed,
        inverse: Inverse::Numeric,
        pins_output: PinsOutput {
            buy: false,
            sell: false,
        },
        signer_bound_output: SignerBound::NEITHER,
        watch: &WATCH,
        proved: &[],
        words: Words::OF_ITS_KIND,
    }
}

static INFO: Info = info(13);

/// The exact-in swap's minimum is a real one.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 1,
    disc: [SWAP, 0, 0, 0, 0, 0, 0, 0],
    data_len: DATA_LEN,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: LIMIT_AT,
}];

/// **The module**, made once a router with its tap ([`Thirteen::made`]):
/// a router reports and shrinks its own tap alone, and a process that
/// runs several routers makes the venue and its tap once for each.
#[derive(Debug, Clone)]
pub struct Thirteen {
    info: &'static Info,
    tap: Arc<Signatures>,
}

impl Thirteen {
    /// **The module of one router**, number 13, with a tap of its own. It
    /// lives as long as the process, as a registry's venues do.
    pub fn made() -> &'static Thirteen {
        Box::leak(Box::new(Thirteen {
            info: &INFO,
            tap: Arc::new(Signatures::new()),
        }))
    }

    /// The same module at the number `id`: what a build that gives it a
    /// number another module has is refused with, and what a row of
    /// another number is not the row of. Its descriptor lives as long as
    /// the process.
    pub fn at(id: VenueId) -> &'static Thirteen {
        let info: &'static Info = Box::leak(Box::new(info(id.0)));
        Box::leak(Box::new(Thirteen {
            info,
            tap: Arc::new(Signatures::new()),
        }))
    }

    /// The tap that watches for this router's venue.
    pub fn tap(&self) -> &Arc<Signatures> {
        &self.tap
    }
}

/// **A pool's account**, field by field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolState {
    pub base: Address,
    pub quote: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    /// The account of [`RATES_PROGRAM`] the pool's rate is read from.
    pub rate: Address,
    pub fee_bps: u16,
}

impl PoolState {
    /// The pool of `base` against `quote` at `key`, reading its rate at
    /// `rate`: its vaults the pool's associated token accounts.
    pub fn new(key: &Address, base: Address, quote: Address, rate: Address, fee_bps: u16) -> Self {
        let vault = |mint: &Address| pda::ata(key, &TOKEN_PROGRAM, mint).unwrap_or_default();
        PoolState {
            base,
            quote,
            base_vault: vault(&base),
            quote_vault: vault(&quote),
            rate,
            fee_bps,
        }
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut d = Vec::with_capacity(POOL_LEN);
        d.extend_from_slice(&POOL_TAG);
        for key in [
            self.base,
            self.quote,
            self.base_vault,
            self.quote_vault,
            self.rate,
        ] {
            d.extend_from_slice(key.as_ref());
        }
        d.extend_from_slice(&self.fee_bps.to_le_bytes());
        d
    }

    /// The pool of an account's bytes; `None` for bytes that are not a
    /// pool's.
    pub fn decode(d: &[u8]) -> Option<PoolState> {
        if d.len() != POOL_LEN || d.get(..8) != Some(&POOL_TAG[..]) {
            return None;
        }
        let key = |n: usize| Address::try_from(d.get(8 + 32 * n..40 + 32 * n)?).ok();
        Some(PoolState {
            base: key(0)?,
            quote: key(1)?,
            base_vault: key(2)?,
            quote_vault: key(3)?,
            rate: key(4)?,
            fee_bps: u16::from_le_bytes(d.get(168..170)?.try_into().ok()?),
        })
    }
}

/// **A rate's account**: one atom of the base is worth `num / den` atoms
/// of the quote.
pub fn rate_bytes(num: u64, den: u64) -> Vec<u8> {
    let mut d = Vec::with_capacity(RATE_LEN);
    d.extend_from_slice(&RATE_TAG);
    d.extend_from_slice(&num.to_le_bytes());
    d.extend_from_slice(&den.to_le_bytes());
    d
}

/// The rate of an account's bytes, neither part zero.
fn rate_of(d: &[u8]) -> Option<(u64, u64)> {
    if d.len() != RATE_LEN || d.get(..8) != Some(&RATE_TAG[..]) {
        return None;
    }
    let num = u64::from_le_bytes(d.get(8..16)?.try_into().ok()?);
    let den = u64::from_le_bytes(d.get(16..24)?.try_into().ok()?);
    (num > 0 && den > 0).then_some((num, den))
}

/// A pool's account as `open` reads it: a pool's, of two mints.
fn pool_state(role: Role, data: &[u8]) -> Option<PoolState> {
    PoolState::decode(data).filter(|s| role == Role::Pool && s.base != s.quote)
}

impl Venue for Thirteen {
    fn info(&self) -> &'static Info {
        self.info
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&[SWAP]]
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        pool_state(role, data).map(|s| Named {
            mints: [s.base, s.quote],
            vaults: [Some(s.base_vault), Some(s.quote_vault)],
        })
    }

    /// Nothing in a pool's bytes stops it.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|_| true)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [BASE_AT, QUOTE_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(POOL_LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let account = accounts.owned(&at.pool, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if state.base == state.quote {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        if u128::from(state.fee_bps) >= BPS {
            return Err(Refusal::Degenerate("the pool's fee is the whole of a swap"));
        }
        if at
            .mint
            .is_some_and(|mint| mint != state.base && mint != state.quote)
        {
            return Err(Refusal::Degenerate("the pool is not this mint's"));
        }
        Ok(Arc::new(Opened {
            key: at.pool,
            at: *at,
            state,
            venue: self.clone(),
        }))
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // The pool's price is not its vaults': no bound reads them.
            max_impact_bps: 0,
            caps: 0,
            rules: &RULES,
        }
    }
}

/// A pool, opened.
#[derive(Debug, Clone)]
struct Opened {
    key: Address,
    at: Candidate,
    state: PoolState,
    venue: Thirteen,
}

fn side(mint: Address) -> Side {
    Side {
        mint,
        token_program: TOKEN_PROGRAM,
        native: false,
    }
}

/// One way across the pool, and the rate it is paid at: `n / d` atoms of
/// the output an atom of the input.
struct Way {
    input: Address,
    output: Address,
    vault_in: Address,
    vault_out: Address,
}

/// `⌈x · n / d⌉`, [`u64::MAX`] past it; `d` is not zero.
fn up(x: u128, n: u128, d: u128) -> u64 {
    x.checked_mul(n)
        .map(|p| p.div_ceil(d))
        .and_then(|q| u64::try_from(q).ok())
        .unwrap_or(u64::MAX)
}

/// `⌊x · n / d⌋`, [`u64::MAX`] past it; `d` is not zero.
fn down(x: u128, n: u128, d: u128) -> u64 {
    x.checked_mul(n)
        .map(|p| p / d)
        .and_then(|q| u64::try_from(q).ok())
        .unwrap_or(u64::MAX)
}

impl Opened {
    fn way(&self, input: &Address) -> Result<Way, Refusal> {
        let s = &self.state;
        if *input == s.base {
            Ok(Way {
                input: s.base,
                output: s.quote,
                vault_in: s.base_vault,
                vault_out: s.quote_vault,
            })
        } else if *input == s.quote {
            Ok(Way {
                input: s.quote,
                output: s.base,
                vault_in: s.quote_vault,
                vault_out: s.base_vault,
            })
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// The rate of `way`, as `(n, d)`: `n / d` atoms of its output an
    /// atom of its input.
    fn rate(&self, way: &Way, accounts: &dyn Accounts) -> Result<(u128, u128), Refusal> {
        let account = accounts.owned(&self.state.rate, &RATES_PROGRAM)?;
        let (num, den) = rate_of(&account.data).ok_or(Refusal::Degenerate(
            "the pool's rate account does not read as a rate",
        ))?;
        Ok(if way.input == self.state.base {
            (u128::from(num), u128::from(den))
        } else {
            (u128::from(den), u128::from(num))
        })
    }

    /// What the output's vault holds.
    fn depth(&self, way: &Way, accounts: &dyn Accounts) -> Result<u64, Refusal> {
        let account = accounts.owned(&way.vault_out, &TOKEN_PROGRAM)?;
        let read = token_account::decode(&account.data, &TOKEN_PROGRAM)
            .filter(|read| read.mint == way.output)
            .ok_or(Refusal::Degenerate(
                "a vault is not a token account of its mint",
            ))?;
        if read.frozen {
            return Err(Refusal::Inactive("a vault of the pool is frozen"));
        }
        Ok(read.amount)
    }
}

impl Pool for Opened {
    fn info(&self) -> &'static Info {
        self.venue.info
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: side(self.state.base),
            quote: side(self.state.quote),
        }
    }

    /// The two vaults, then the rate's account.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let s = &self.state;
        vec![s.base_vault, s.quote_vault, s.rate]
    }

    /// The fee stated is the pool's, in the input.
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let way = self.way(&q.input)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let (n, d) = self.rate(&way, q.accounts)?;
        let depth = self.depth(&way, q.accounts)?;
        let fee = up(u128::from(q.amount), u128::from(self.state.fee_bps), BPS);
        let net = q.amount - fee.min(q.amount);
        let amount = down(u128::from(net), n, d);
        if amount == 0 || amount > depth {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount,
            fee_amount: fee,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    /// The rate less the fee, rounded once: up for what an input is worth,
    /// down for what an output costs.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let way = self.way(&q.input)?;
        let (n, d) = self.rate(&way, q.accounts)?;
        if self.depth(&way, q.accounts)? == 0 {
            return Err(Refusal::NoDepth);
        }
        let kept = BPS - u128::from(self.state.fee_bps);
        let (n, d) = (n * kept, d * BPS);
        Ok(match q.mode {
            Mode::ExactIn => up(u128::from(q.amount), n, d),
            Mode::ExactOut => down(u128::from(q.amount), d, n),
        })
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let way = match self.way(&req.input) {
            Ok(way) if way.output == req.output => way,
            _ => return Err(Decline::Layout("the mints are not the pool's")),
        };
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        let no_address = Decline::Layout("a wallet's token account has no address");
        let source = pda::ata(&req.trader, &TOKEN_PROGRAM, &way.input).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &TOKEN_PROGRAM, &way.output).ok_or(no_address)?;
        let mut data = vec![SWAP];
        data.extend_from_slice(&req.amount_in.to_le_bytes());
        data.extend_from_slice(&req.min_out().to_le_bytes());
        let needs = |address: Address, owner: Address, mint: Address| TokenAccount {
            address,
            owner,
            mint,
            token_program: TOKEN_PROGRAM,
        };
        Ok(Leg {
            swap: Instruction {
                program_id: PROGRAM,
                accounts: vec![
                    AccountMeta::new(self.key, false),
                    AccountMeta::new_readonly(self.state.rate, false),
                    AccountMeta::new(way.vault_in, false),
                    AccountMeta::new(way.vault_out, false),
                    AccountMeta::new(source, false),
                    AccountMeta::new(destination, false),
                    AccountMeta::new_readonly(req.trader, true),
                    AccountMeta::new_readonly(way.input, false),
                    AccountMeta::new_readonly(way.output, false),
                    AccountMeta::new_readonly(TOKEN_PROGRAM, false),
                ],
                data,
            },
            amount_in_at: Some(AMOUNT_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![
                needs(source, req.trader, way.input),
                needs(destination, req.recipient, way.output),
            ],
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS,
        })
    }

    /// The pool from its account again: nothing is derived to keep.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(self.venue.open(&self.at, accounts))
    }
}

/// **What the venue's tap keeps**: the signature of each transaction that
/// names the venue's program, 64 bytes each, under its bound; told to
/// shrink, it forgets the oldest and lets go of the memory they held.
///
/// It is told to shrink only when its router's readiness looks at the
/// ledger, at each readiness pass, every 250 ms or sooner when
/// readiness is woken: between two passes it holds what it was told.
#[derive(Debug)]
pub struct Signatures {
    kept: Mutex<Vec<[u8; 64]>>,
    evicted: AtomicU64,
    accounts: AtomicU64,
}

/// The tap's part of the ledger: its name, and its bound in bytes.
pub const TAP_PART: &str = "seam.thirteen.signatures";
pub const TAP_BOUND: u64 = 64 * 1_024;
const SIGNATURE_BYTES: u64 = 64;

impl Signatures {
    pub const fn new() -> Signatures {
        Signatures {
            kept: Mutex::new(Vec::new()),
            evicted: AtomicU64::new(0),
            accounts: AtomicU64::new(0),
        }
    }

    /// The signatures it holds, in the order it was told them.
    pub fn signatures(&self) -> Vec<[u8; 64]> {
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The writes of the venue's accounts it was told of.
    pub fn accounts(&self) -> u64 {
        self.accounts.load(Ordering::Relaxed)
    }

    /// The signatures its memory has room for.
    pub fn capacity(&self) -> usize {
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .capacity()
    }
}

impl Default for Signatures {
    fn default() -> Signatures {
        Signatures::new()
    }
}

impl Tap for Signatures {
    fn transaction(&self, tx: &TxSeen) {
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(tx.signature);
    }

    fn account(&self, _w: &AccountWrite) {
        self.accounts.fetch_add(1, Ordering::Relaxed);
    }

    fn report(&self) -> PartReport {
        let held = self
            .kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len() as u64;
        let evicted = self.evicted.load(Ordering::Relaxed);
        PartReport {
            name: TAP_PART,
            tier: Tier::Fixed,
            entries: held,
            bytes: held * SIGNATURE_BYTES,
            bound: TAP_BOUND,
            evicted,
            evicted_bytes: evicted * SIGNATURE_BYTES,
            refused: 0,
            oldest_slots: None,
            reported: held > 0 || evicted > 0,
        }
    }

    fn shrink(&self, to_bytes: u64) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let keep = usize::try_from(to_bytes / SIGNATURE_BYTES).unwrap_or(usize::MAX);
        if kept.len() > keep {
            let gone = kept.len() - keep;
            kept.drain(..gone);
            kept.shrink_to_fit();
            self.evicted.fetch_add(gone as u64, Ordering::Relaxed);
        }
    }
}
