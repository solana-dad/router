//! **KitVaults: a constant-product pool priced on its two vaults**, at any
//! fee, each side a mint of the token program or of Token-2022.
//!
//! The pool's account names its two mints, their token programs and the
//! vault of each, and its fee; a quote reads the two vaults and each mint
//! of Token-2022, whose transfer fee it prices as it is charged at the
//! clock's epoch: on the way in the pool prices what arrives, and on the
//! way out the trader receives what is left. A mint its issuer paused does
//! not trade; one that calls a program on transfer, or does not transfer,
//! is not priced.
//!
//! What the made-up program does, on `x` and `y`, what the vaults hold of
//! the input and of the output, and `n`, what arrives less the fee
//! `⌈arrived · bps / 10⁴⌉`:
//!
//! - exact in, it sends `⌊y · n / (x + n)⌋`;
//! - exact out, for `s` sent it takes the least that arrives with a net of
//!   `⌈x · s / (y − s)⌉`, on both sides;
//! - its spot rate is `y · (10⁴ − bps) / (x · 10⁴)`.
//!
//! A pool can say its vaults are shared, as a program that keeps one
//! vault a mint for all its pools does ([`Pool::shared`]): two pools may
//! then read the same vaults ([`VaultsSpec::vaults`]), and its account
//! names none as its own.
//!
//! A pool is found by a scan of either of its mints; the pool of a coin
//! against wrapped SOL at the address derived from the two
//! ([`canonical`]) is also derived from the coin, and is where a complete
//! [`crate::KitCurve`] moves to.

use std::sync::Arc;

use dad_token::address::{is_token_program, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::fee::TransferFeeConfig;
use dad_token::{account as token_account, mint as token_mint, pda};
use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Account, AccountMeta, Accounts, Address, Candidate, Clock, Decline, FloorRule, Image, Info,
    Instruction, Inverse, Kind, Leg, LegReq, Mode, Named, Pair, PinsOutput, Pool, Query, Quoted,
    Refusal, Role, Row, Scan, Side, SignerBound, TokenAccount, Venue, Walk, Watch, Worked,
};

use crate::accounts::{self, address, token_account as holding, Chain, Mint, LAMPORTS};
use crate::math::{self, BPS};
use crate::wrong::{self, Wrong};

/// The pool's program.
pub const PROGRAM: Address = address("kit vaults program");
/// The length of a pool's account.
pub const LEN: usize = 203;
const TAG: [u8; 8] = *b"kitvault";
/// Where the account keeps its two mints: what a scan reads.
pub const BASE_AT: usize = 8;
pub const QUOTE_AT: usize = 40;

const EXACT_IN: u8 = 0;
const EXACT_OUT: u8 = 1;
const DATA_LEN: u16 = 17;
const AMOUNT_AT: u16 = 1;
const LIMIT_AT: u16 = 9;
/// What a leg is declared at, and what each side of Token-2022 adds.
const COMPUTE_UNITS: u32 = 30_000;
const TOKEN_2022_COMPUTE_UNITS: u32 = 10_000;

const STOPPED: Refusal = Refusal::Inactive("the pool's swaps are stopped");

static WATCH: [Watch; 1] = [Watch {
    owner: PROGRAM,
    role: Role::Pool,
    prefix: &TAG,
    len: Some(LEN),
}];

static INFO: Info = Info {
    id: crate::VAULTS_ID,
    name: "KitVaults",
    label: "Kit Vaults",
    aliases: &["kit-vaults"],
    program: PROGRAM,
    image: Image::Upgradeable(160_000),
    also_loads: &[],
    kind: Kind::Vaults,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &WATCH,
    proved: &[],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// The instruction whose limit is a real minimum: the exact-in swap.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 1,
    disc: [EXACT_IN, 0, 0, 0, 0, 0, 0, 0],
    data_len: DATA_LEN,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: LIMIT_AT,
}];

/// The module, honest or with one wrong ([`KitVaults::twin`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KitVaults {
    wrong: Option<Wrong>,
    /// Whether it judges every wallet, and not [`crate::JUDGED`] and the
    /// like alone.
    judges: bool,
}

/// The honest module: what a registry is handed.
pub static KIT_VAULTS: KitVaults = KitVaults::HONEST;

/// **The honest module, of a venue that judges every wallet** by its
/// [`crate::standing`]: each pool names it for whoever asks, and has no leg
/// for a wallet whose own is not held. It is [`KIT_VAULTS`] otherwise, its
/// number too: a registry takes one of the two.
pub static KIT_JUDGES: KitVaults = KitVaults {
    judges: true,
    ..KitVaults::HONEST
};

impl KitVaults {
    pub const HONEST: KitVaults = KitVaults {
        wrong: None,
        judges: false,
    };

    /// The wrongs the contract's checks catch on a pool of the venue:
    /// every one ([`Wrong::NoScan`] on a pool that is not derived).
    pub const TWINS: [Wrong; 11] = Wrong::ALL;

    /// The module with one wrong answer, and every other its own.
    pub const fn twin(wrong: Wrong) -> KitVaults {
        KitVaults {
            wrong: Some(wrong),
            ..KitVaults::HONEST
        }
    }

    pub const fn wrong(&self) -> Option<Wrong> {
        self.wrong
    }
}

/// **The pool of `base` against `quote` at a derived address**: the
/// program's for `pool` and the two mints.
pub fn canonical(base: &Address, quote: &Address) -> Option<Address> {
    pda::find(&[b"pool", base.as_ref(), quote.as_ref()], &PROGRAM).map(|(key, _)| key)
}

/// **A pool's account**, field by field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaultsState {
    pub base: Address,
    pub quote: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub base_program: Address,
    pub quote_program: Address,
    pub fee_bps: u16,
    /// The pool's swaps are stopped.
    pub stopped: bool,
    /// The pool says its vaults are shared ([`Pool::shared`]).
    pub shared: bool,
    /// It says they are only paid into ([`Pool::paid`]).
    pub paid: bool,
}

impl VaultsState {
    pub fn bytes(&self) -> Vec<u8> {
        let mut d = Vec::with_capacity(LEN);
        d.extend_from_slice(&TAG);
        for key in [
            self.base,
            self.quote,
            self.base_vault,
            self.quote_vault,
            self.base_program,
            self.quote_program,
        ] {
            d.extend_from_slice(key.as_ref());
        }
        d.extend_from_slice(&self.fee_bps.to_le_bytes());
        d.push(u8::from(self.stopped) | (u8::from(self.shared) << 1) | (u8::from(self.paid) << 2));
        d
    }

    /// The pool of an account's bytes; `None` for bytes that are not a
    /// pool's.
    pub fn decode(d: &[u8]) -> Option<VaultsState> {
        if d.len() != LEN || d.get(..8) != Some(&TAG[..]) {
            return None;
        }
        let key = |n: usize| Address::try_from(d.get(8 + 32 * n..40 + 32 * n)?).ok();
        Some(VaultsState {
            base: key(0)?,
            quote: key(1)?,
            base_vault: key(2)?,
            quote_vault: key(3)?,
            base_program: key(4)?,
            quote_program: key(5)?,
            fee_bps: u16::from_le_bytes(d.get(200..202)?.try_into().ok()?),
            stopped: match d.get(202)? {
                flags @ 0..=7 => flags & 1 == 1,
                _ => return None,
            },
            shared: d.get(202)? & 2 == 2,
            paid: d.get(202)? & 4 == 4,
        })
    }
}

/// **A pool to put on a made-up chain**: its address, its account, and
/// what its two vaults hold, the base's first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaultsSpec {
    pub key: Address,
    pub state: VaultsState,
    pub reserves: [u64; 2],
}

impl VaultsSpec {
    /// A pool at `key` of `base` against `quote`, both of the token
    /// program, at 30 basis points; its vaults the pool's own associated
    /// token accounts.
    pub fn new(key: Address, base: Address, quote: Address, reserves: [u64; 2]) -> VaultsSpec {
        VaultsSpec {
            key,
            state: VaultsState {
                base,
                quote,
                base_vault: Address::default(),
                quote_vault: Address::default(),
                base_program: TOKEN_PROGRAM,
                quote_program: TOKEN_PROGRAM,
                fee_bps: 30,
                stopped: false,
                shared: false,
                paid: false,
            },
            reserves,
        }
        .programs(TOKEN_PROGRAM, TOKEN_PROGRAM)
    }

    /// The pool of `coin` against wrapped SOL at its derived address
    /// ([`canonical`]).
    ///
    /// # Panics
    ///
    /// Where no address is derived: one pair in 2²⁵⁵.
    pub fn canonical(coin: Address, reserves: [u64; 2]) -> VaultsSpec {
        let key = canonical(&coin, &WRAPPED_SOL_MINT).expect("a pool's address is derived");
        VaultsSpec::new(key, coin, WRAPPED_SOL_MINT, reserves)
    }

    /// The same pool, its mints of these token programs, and its vaults
    /// their accounts.
    ///
    /// # Panics
    ///
    /// Where a vault's address is not derived: one in 2²⁵⁵.
    pub fn programs(mut self, base_program: Address, quote_program: Address) -> VaultsSpec {
        let vault = |mint: &Address, program: &Address| {
            pda::ata(&self.key, program, mint).expect("a vault's address is derived")
        };
        self.state.base_program = base_program;
        self.state.quote_program = quote_program;
        self.state.base_vault = vault(&self.state.base, &base_program);
        self.state.quote_vault = vault(&self.state.quote, &quote_program);
        self
    }

    pub const fn fee(mut self, bps: u16) -> VaultsSpec {
        self.state.fee_bps = bps;
        self
    }

    pub const fn stopped(mut self, stopped: bool) -> VaultsSpec {
        self.state.stopped = stopped;
        self
    }

    /// The same pool, saying its vaults are shared ([`Pool::shared`]).
    pub const fn shared(mut self, shared: bool) -> VaultsSpec {
        self.state.shared = shared;
        self
    }

    /// The same pool, saying its shared vaults are only paid into
    /// ([`Pool::paid`]).
    pub const fn paid(mut self, paid: bool) -> VaultsSpec {
        self.state.paid = paid;
        self
    }

    /// The same pool, its vaults at these addresses: another pool's, where
    /// two share them. Put after [`VaultsSpec::programs`], which derives
    /// them again.
    pub const fn vaults(mut self, base: Address, quote: Address) -> VaultsSpec {
        self.state.base_vault = base;
        self.state.quote_vault = quote;
        self
    }

    /// What a pool is opened from.
    pub const fn candidate(&self) -> Candidate {
        Candidate::account(self.key)
    }

    pub fn account(&self) -> Account {
        accounts::account(PROGRAM, self.state.bytes(), LAMPORTS)
    }

    /// Puts the pool and its two vaults on `chain`, and each mint the
    /// chain says nothing of, with no extension, under its side's token
    /// program. Its address.
    pub fn put(&self, chain: &mut Chain) -> Address {
        let s = &self.state;
        let sides = [
            (s.base, s.base_vault, s.base_program, self.reserves[0]),
            (s.quote, s.quote_vault, s.quote_program, self.reserves[1]),
        ];
        chain.put(self.key, self.account());
        for (mint, vault, program, amount) in sides {
            chain.put(vault, holding(&mint, &self.key, amount, &program));
            let made = Mint {
                token_program: program,
                ..Mint::spl(6)
            };
            chain.put_if_unknown(mint, made.account());
        }
        self.key
    }
}

impl Venue for KitVaults {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// A swap, exact in or exact out: the first byte of its data.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&[EXACT_IN], &[EXACT_OUT]]
    }

    /// The coin's pool against wrapped SOL.
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        if *mint == WRAPPED_SOL_MINT {
            return Vec::new();
        }
        canonical(mint, &WRAPPED_SOL_MINT)
            .map(|key| Candidate::of_mint(key, *mint))
            .into_iter()
            .collect()
    }

    /// The base and the quote, each with its vault; none where the pool
    /// says they are shared: what they hold is not its depth.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let named = pool_state(role, data).map(|s| Named {
            mints: [s.base, s.quote],
            vaults: match s.shared {
                false => [Some(s.base_vault), Some(s.quote_vault)],
                true => [None, None],
            },
        });
        wrong::names(self.wrong, named)
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        wrong::trading(self.wrong, pool_state(role, data).map(|s| !s.stopped))
    }

    /// A pool of `mint` as its base and as its quote.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        let scans = [BASE_AT, QUOTE_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec();
        wrong::scan(self.wrong, scans)
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let account = accounts.owned(&at.pool, &PROGRAM)?;
        let state = VaultsState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if state.base == state.quote {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        if !is_token_program(&state.base_program) || !is_token_program(&state.quote_program) {
            return Err(Refusal::Degenerate(
                "a token program of the pool is not a token program",
            ));
        }
        if state.fee_bps >= BPS as u16 {
            return Err(Refusal::Degenerate("the pool's fee is the whole of a swap"));
        }
        if at
            .mint
            .is_some_and(|mint| mint != state.base && mint != state.quote)
        {
            return Err(Refusal::Degenerate("the pool is not this mint's"));
        }
        Ok(Arc::new(Opened {
            at: *at,
            state,
            venue: *self,
            worked: Worked::NONE,
        }))
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // The bound reads the pool's two vaults: it has a meaning here.
            max_impact_bps: 500,
            caps: CAP_EXACT_OUT_PINNED,
            rules: &RULES,
        }
    }
}

/// A pool's account as `open` reads it: a pool's, of two mints.
fn pool_state(role: Role, data: &[u8]) -> Option<VaultsState> {
    VaultsState::decode(data).filter(|s| role == Role::Pool && s.base != s.quote)
}

/// A pool, opened: the candidate it was opened as, its account, and what
/// it worked out of the others.
#[derive(Debug, Clone)]
struct Opened {
    at: Candidate,
    state: VaultsState,
    venue: KitVaults,
    worked: Worked<Read>,
}

/// What a pool's quotes read: each vault's balance and what each mint
/// withholds, the base's and the quote's, each as it is refused.
#[derive(Debug, Clone)]
struct Read {
    balances: [Result<u64, Refusal>; 2],
    fees: [Result<Option<TransferFeeConfig>, Refusal>; 2],
}

/// One way across the pool: the side that gives and its vault, the side
/// that receives and its vault.
struct Way {
    gives: Side,
    vault_in: Address,
    receives: Side,
    vault_out: Address,
}

/// What a swap is priced on: what the vaults hold of the input and of the
/// output, and what each mint withholds on a transfer.
struct Held {
    reserve_in: u64,
    reserve_out: u64,
    fee_in: Option<TransferFeeConfig>,
    fee_out: Option<TransferFeeConfig>,
}

/// What arrives of `sent` across a mint of `fee` at `epoch`.
fn left(fee: &Option<TransferFeeConfig>, sent: u64, epoch: u64) -> Option<u64> {
    match fee {
        Some(fee) => fee.amount_after_fee(sent, epoch),
        None => Some(sent),
    }
}

/// The least sent across a mint of `fee` for `left` to arrive at `epoch`.
fn sent_for(fee: &Option<TransferFeeConfig>, left: u64, epoch: u64) -> Option<u64> {
    match fee {
        Some(fee) => fee.active(epoch).pre_fee_amount(left),
        None => Some(left),
    }
}

impl Opened {
    /// Whether the venue judges `trader` by its [`crate::standing`].
    fn judges(&self, trader: &Address) -> bool {
        self.venue.judges || [crate::JUDGED, crate::JUDGED_TWICE].contains(trader)
    }

    /// The way `req` crosses the pool, its mints the pool's.
    fn crossed(&self, req: &LegReq) -> Result<Way, Decline> {
        match self.way(&req.input) {
            Ok(way) if way.receives.mint == req.output => Ok(way),
            _ => Err(Decline::Layout("the mints are not the pool's")),
        }
    }

    fn side(mint: Address, token_program: Address) -> Side {
        Side {
            mint,
            token_program,
            native: false,
        }
    }

    fn way(&self, input: &Address) -> Result<Way, Refusal> {
        let s = &self.state;
        let (base, quote) = (
            Self::side(s.base, s.base_program),
            Self::side(s.quote, s.quote_program),
        );
        if *input == s.base {
            Ok(Way {
                gives: base,
                vault_in: s.base_vault,
                receives: quote,
                vault_out: s.quote_vault,
            })
        } else if *input == s.quote {
            Ok(Way {
                gives: quote,
                vault_in: s.quote_vault,
                receives: base,
                vault_out: s.base_vault,
            })
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// A vault's balance: a token account of its side's mint and program,
    /// that can move.
    fn balance(accounts: &dyn Accounts, vault: &Address, side: &Side) -> Result<u64, Refusal> {
        let account = accounts.owned(vault, &side.token_program)?;
        let read = token_account::decode(&account.data, &side.token_program)
            .filter(|read| read.mint == side.mint)
            .ok_or(Refusal::Degenerate(
                "a vault is not a token account of its mint",
            ))?;
        if read.frozen {
            return Err(Refusal::Inactive("a vault of the pool is frozen"));
        }
        Ok(read.amount)
    }

    /// What a mint of Token-2022 withholds on a transfer now.
    fn transfer_fee(
        accounts: &dyn Accounts,
        side: &Side,
    ) -> Result<Option<TransferFeeConfig>, Refusal> {
        if side.token_program != TOKEN_2022_PROGRAM {
            return Ok(None);
        }
        let mint = accounts.owned(&side.mint, &TOKEN_2022_PROGRAM)?;
        let guards = token_mint::transfer_guards(&mint.data)?;
        if guards.paused {
            return Err(Refusal::Inactive("a mint of the pool is paused"));
        }
        if guards.blocks_transfer() {
            return Err(Refusal::Unsupported(
                "a mint of the pool calls a program on transfer, or does not transfer",
            ));
        }
        Ok(token_mint::transfer_fee_config(&mint.data)?)
    }

    /// What a quote and a spot answer of `input` read, refused as both
    /// are refused for the pool's state.
    fn held(&self, input: &Address, accounts: &dyn Accounts) -> Result<Held, Refusal> {
        let way = self.way(input)?;
        if self.state.stopped {
            return Err(STOPPED);
        }
        if let Some(read) = self.worked.at(accounts) {
            let (i, o) = if *input == self.state.base {
                (0, 1)
            } else {
                (1, 0)
            };
            return Ok(Held {
                reserve_in: read.balances[i].clone()?,
                reserve_out: read.balances[o].clone()?,
                fee_in: read.fees[i].clone()?,
                fee_out: read.fees[o].clone()?,
            });
        }
        Ok(Held {
            reserve_in: Self::balance(accounts, &way.vault_in, &way.gives)?,
            reserve_out: Self::balance(accounts, &way.vault_out, &way.receives)?,
            fee_in: Self::transfer_fee(accounts, &way.gives)?,
            fee_out: Self::transfer_fee(accounts, &way.receives)?,
        })
    }

    fn build(&self, req: &LegReq, way: &Way) -> Result<Leg, Decline> {
        let pair = self.pair();
        if req.pays_another_wallet() && !INFO.pays_another_wallet(&pair, &req.input) {
            return Err(Decline::Recipient("the venue pays only the signer"));
        }
        if req.mode == Mode::ExactOut && !INFO.pins(&pair, &req.input) {
            return Err(Decline::ExactOutShape("the venue pins no output this way"));
        }
        if self.state.stopped {
            return Err(STOPPED.into());
        }
        let no_address = Decline::Layout("a wallet's token account has no address");
        let (gives, receives) = (&way.gives, &way.receives);
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        let (op, amount, limit, amount_in_at) = match req.mode {
            Mode::ExactIn => (EXACT_IN, req.amount_in, req.min_out(), Some(AMOUNT_AT)),
            Mode::ExactOut => (EXACT_OUT, req.amount_out, req.max_in(), None),
        };
        let mut data = vec![op];
        data.extend_from_slice(&amount.to_le_bytes());
        data.extend_from_slice(&limit.to_le_bytes());
        let extended = [gives, receives]
            .iter()
            .filter(|side| side.token_program == TOKEN_2022_PROGRAM)
            .count() as u32;
        let needs = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        Ok(Leg {
            swap: Instruction {
                program_id: PROGRAM,
                accounts: vec![
                    AccountMeta::new(self.at.pool, false),
                    AccountMeta::new(self.state.base_vault, false),
                    AccountMeta::new(self.state.quote_vault, false),
                    AccountMeta::new(source, false),
                    AccountMeta::new(destination, false),
                    AccountMeta::new_readonly(req.trader, true),
                    AccountMeta::new_readonly(gives.mint, false),
                    AccountMeta::new_readonly(receives.mint, false),
                    AccountMeta::new_readonly(gives.token_program, false),
                    AccountMeta::new_readonly(receives.token_program, false),
                ],
                data,
            },
            amount_in_at,
            amount_in_mask: None,
            source,
            destination,
            input_token_program: gives.token_program,
            output_token_program: receives.token_program,
            before: Vec::new(),
            token_accounts: vec![
                needs(source, req.trader, gives),
                needs(destination, req.recipient, receives),
            ],
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS + TOKEN_2022_COMPUTE_UNITS * extended,
        })
    }
}

impl Pool for Opened {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.at.pool
    }

    fn pair(&self) -> Pair {
        let s = &self.state;
        Pair {
            base: Self::side(s.base, s.base_program),
            quote: Self::side(s.quote, s.quote_program),
        }
    }

    /// The two vaults, then each mint of Token-2022, the input's first.
    fn reads(&self, input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let s = &self.state;
        let mut keys = vec![s.base_vault, s.quote_vault];
        let mut mints = [(s.base, s.base_program), (s.quote, s.quote_program)];
        if *input == s.quote {
            mints.reverse();
        }
        keys.extend(
            mints
                .iter()
                .filter(|(_, program)| *program == TOKEN_2022_PROGRAM)
                .map(|(mint, _)| *mint),
        );
        keys
    }

    /// Its two vaults, where it says they are shared.
    fn shared(&self, key: &Address) -> bool {
        let s = &self.state;
        s.shared && (*key == s.base_vault || *key == s.quote_vault)
    }

    /// The same two, where it says they are only paid into.
    fn paid(&self, key: &Address) -> bool {
        self.state.paid && self.shared(key)
    }

    /// The fee stated is the pool's, in the input: not what a mint
    /// withholds.
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let honest = || -> Result<Quoted, Refusal> {
            if q.amount == 0 {
                return Err(Refusal::Degenerate("zero amount"));
            }
            let held = self.held(&q.input, q.accounts)?;
            let (x, y) = (held.reserve_in, held.reserve_out);
            if x == 0 || y == 0 {
                return Err(Refusal::NoDepth);
            }
            let epoch = q.clock.epoch;
            let bps = self.state.fee_bps;
            let (amount, fee) = match q.mode {
                Mode::ExactIn => {
                    let arrived = left(&held.fee_in, q.amount, epoch).ok_or(Refusal::NoDepth)?;
                    let fee = math::fee(arrived, bps);
                    let net = arrived - fee;
                    x.checked_add(arrived).ok_or(Refusal::NoDepth)?;
                    // Under `y`: the quotient of `y · n` by more than `n`.
                    let sent = (u128::from(y) * u128::from(net) / (u128::from(x) + u128::from(net)))
                        as u64;
                    (
                        left(&held.fee_out, sent, epoch).ok_or(Refusal::NoDepth)?,
                        fee,
                    )
                }
                Mode::ExactOut => {
                    let sent = sent_for(&held.fee_out, q.amount, epoch).ok_or(Refusal::NoDepth)?;
                    if sent >= y {
                        return Err(Refusal::NoDepth);
                    }
                    let net = math::ratio_up(x, sent, y - sent).ok_or(Refusal::NoDepth)?;
                    let arrives = math::gross_for(net, bps).ok_or(Refusal::NoDepth)?;
                    x.checked_add(arrives).ok_or(Refusal::NoDepth)?;
                    let paid = sent_for(&held.fee_in, arrives, epoch).ok_or(Refusal::NoDepth)?;
                    (paid, arrives - net)
                }
            };
            if amount == 0 {
                return Err(Refusal::NoDepth);
            }
            Ok(Quoted {
                amount,
                fee_amount: fee,
                fee_mint: q.input,
                walk_steps: None,
            })
        };
        wrong::quote(self.venue.wrong, q.mode, honest())
    }

    /// The rate of the two vaults and the fee, and what each mint
    /// withholds as it is charged at the amount: of what is sent in, what
    /// arrives is priced, and of what the pool sends, what is left is the
    /// answer; for an amount of the output, the least the pool sends that
    /// leaves it costs its worth, and the answer is the least sent in that
    /// leaves the pool that.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let held = self.held(&q.input, q.accounts)?;
        let exact_in = Query {
            mode: Mode::ExactIn,
            ..*q
        };
        if wrong::spot_by_depth(self.venue.wrong, || self.quote(&exact_in).err()) {
            return Err(Refusal::NoDepth);
        }
        let (x, y) = (held.reserve_in, held.reserve_out);
        let epoch = q.clock.epoch;
        // A mint that leaves nothing of the largest transfer leaves
        // nothing of any: nothing trades across it.
        let trades = |fee| left(fee, u64::MAX, epoch) != Some(0);
        if x == 0 || y == 0 || !trades(&held.fee_in) || !trades(&held.fee_out) {
            return Err(Refusal::NoDepth);
        }
        let kept =
            u128::from(BPS - u64::from(wrong::spot_fee(self.venue.wrong, self.state.fee_bps)));
        let (n, d) = (u128::from(y) * kept, u128::from(x) * u128::from(BPS));
        match q.mode {
            Mode::ExactIn => {
                let arrived = left(&held.fee_in, q.amount, epoch).ok_or(Refusal::NoDepth)?;
                let sent = math::up(arrived, n, d);
                if sent == u64::MAX {
                    return Ok(sent);
                }
                left(&held.fee_out, sent, epoch).ok_or(Refusal::NoDepth)
            }
            Mode::ExactOut => {
                let sent = sent_for(&held.fee_out, q.amount, epoch);
                let takes = math::down(sent.unwrap_or(q.amount), d, n);
                Ok(sent
                    .and_then(|_| sent_for(&held.fee_in, takes, epoch))
                    .unwrap_or(u64::MAX))
            }
        }
    }

    fn trader_needs(&self, trader: &Address) -> Vec<Address> {
        match self.judges(trader) || *trader == crate::JUDGED_BY_NONE {
            true => vec![crate::standing(trader)],
            false => Vec::new(),
        }
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.crossed(req)?;
        if [crate::UNSERVED, crate::UNSERVED_TWICE].contains(&req.trader) {
            return Err(Decline::Trader("not a wallet the vaults serve"));
        }
        if self.judges(&req.trader) {
            crate::judged(&req.trader, accounts)?;
        }
        self.leg_shape(req, accounts, clock)
    }

    /// The leg, the wallet not judged.
    fn leg_shape(&self, req: &LegReq, _: &dyn Accounts, _: &Clock) -> Result<Leg, Decline> {
        let way = self.crossed(req)?;
        if req.trader == crate::MISCONFIGURED {
            return Err(Decline::Config("the config is short"));
        }
        let vaults = [self.state.base_vault, self.state.quote_vault];
        wrong::leg(self.venue.wrong, req, &vaults, |req| self.build(req, &way))
    }

    /// The pool from its account again: nothing is derived to keep.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(self.venue.open(&self.at, accounts))
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        let Pair { base, quote } = self.pair();
        let sides = [
            (self.state.base_vault, base),
            (self.state.quote_vault, quote),
        ];
        self.worked = Worked::out(accounts, |accounts| Read {
            balances: sides.map(|(vault, side)| Self::balance(accounts, &vault, &side)),
            fees: sides.map(|(_, side)| Self::transfer_fee(accounts, &side)),
        });
    }
}
