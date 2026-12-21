//! **KitWalk: a pool that walks arrays**: its liquidity sits in bins, each
//! at one price, eight bins an array, and each array names its pool.
//!
//! The pool's account names its two mints and their vaults, the bin its
//! price is at, the price of bin 0 and the step from one bin to the next,
//! and its fee. Bin `i` trades at `p₀ + i · step` atoms of the quote for
//! 2³² atoms of the base ([`ONE`] is a price of one), and holds what it
//! has of each. A buy takes the base of the bins from the active one up,
//! a sale the quote of the bins from the active one down, each bin at its
//! own price, after the fee `⌈in · bps / 10⁴⌉` is taken from the input. A
//! swap names at most [`MAX_ARRAYS`] arrays, the active bin's first, and
//! fewer where its caller's [`Walk`] says; an array not on chain ends the
//! walk. The spot rate is the price of the first bin with liquidity that
//! way, the fee taken.
//!
//! Both mints are of the token program: a mint of Token-2022 is not
//! priced. The program pins no output: an exact-out query is
//! `unsupported`, and a leg is declined as `exact_out_shape`.
//!
//! What a pool derives is its arrays' addresses ([`array_of`]): opened, it
//! derives those of the active array and of the two on either side, and
//! opened again at a new state ([`Pool::reopen`]) it keeps them while its
//! price stays in the same array. A quote derives none, and a leg only
//! the wallets' two token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::pda;
use dad_venue::row::{MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Account, AccountMeta, Accounts, Address, Candidate, Clock, Decline, Direction, FloorRule, Held,
    Image, Info, Instruction, Inverse, Kind, Leg, LegReq, Mode, Named, Pair, PinsOutput, Pool,
    Query, Quoted, Refusal, Role, Row, Scan, Side, SignerBound, TokenAccount, Venue, Walk, Watch,
    Worked,
};

use crate::accounts::{self, address, token_account as holding, Chain, Mint, LAMPORTS};
use crate::math::{self, BPS};
use crate::wrong::{self, Wrong};

/// The pool's program.
pub const PROGRAM: Address = address("kit walk program");
/// The length of a pool's account, and of an array's.
pub const POOL_LEN: usize = 159;
pub const ARRAY_LEN: usize = 172;
/// The bins of an array.
pub const BINS: u32 = 8;
/// The most arrays a swap names.
pub const MAX_ARRAYS: u8 = 3;
/// A price of one atom of the quote for an atom of the base.
pub const ONE: u64 = 1 << 32;
const POOL_TAG: [u8; 8] = *b"kitwalkp";
const ARRAY_TAG: [u8; 8] = *b"kitwalka";
/// Where the pool's account keeps its two mints: what a scan reads.
pub const BASE_AT: usize = 8;
pub const QUOTE_AT: usize = 40;
/// The arrays a pool keeps the address of on either side of its active
/// one: those a swap can name.
const KEPT: u32 = MAX_ARRAYS as u32 - 1;

const SWAP: u8 = 0;
const DATA_LEN: u16 = 17;
const AMOUNT_AT: u16 = 1;
const LIMIT_AT: u16 = 9;
/// What a leg is declared at: the swap, and each bin it steps through.
const COMPUTE_UNITS: u32 = 25_000;
const BIN_COMPUTE_UNITS: u32 = 3_000;
/// What a leg built without its quote's turns declares: the most a
/// transaction has.
const NOT_KNOWN: u32 = 1_400_000;

const STOPPED: Refusal = Refusal::Inactive("the pool's swaps are stopped");

static WATCH: [Watch; 2] = [
    Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &POOL_TAG,
        len: Some(POOL_LEN),
    },
    Watch {
        owner: PROGRAM,
        role: Role::Array,
        prefix: &ARRAY_TAG,
        len: Some(ARRAY_LEN),
    },
];

static INFO: Info = Info {
    id: crate::WALK_ID,
    name: "KitWalk",
    label: "Kit Walk",
    aliases: &["kit-walk"],
    program: PROGRAM,
    image: Image::Upgradeable(240_000),
    also_loads: &[],
    kind: Kind::Walk,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &WATCH,
    proved: &[],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// The one instruction, whose limit is a real minimum.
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

/// The module, honest or with one wrong ([`KitWalk::twin`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KitWalk {
    wrong: Option<Wrong>,
}

/// The honest module: what a registry is handed.
pub static KIT_WALK: KitWalk = KitWalk::HONEST;

impl KitWalk {
    pub const HONEST: KitWalk = KitWalk { wrong: None };

    /// The wrongs the contract's checks catch on a pool of the venue:
    /// every one.
    pub const TWINS: [Wrong; 11] = Wrong::ALL;

    /// The module with one wrong answer, and every other its own.
    pub const fn twin(wrong: Wrong) -> KitWalk {
        KitWalk { wrong: Some(wrong) }
    }

    pub const fn wrong(&self) -> Option<Wrong> {
        self.wrong
    }
}

/// **The address of array `index` of `pool`**: the program's for `array`,
/// the pool and the index.
pub fn array_of(pool: &Address, index: u32) -> Option<Address> {
    pda::find(&[b"array", pool.as_ref(), &index.to_le_bytes()], &PROGRAM).map(|(key, _)| key)
}

/// **A pool's account**, field by field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkState {
    pub base: Address,
    pub quote: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    /// The bin the price is at.
    pub active: u32,
    /// The price of bin 0, and what each bin adds to it, of [`ONE`].
    pub price: u64,
    pub step: u64,
    pub fee_bps: u16,
    /// The pool's swaps are stopped.
    pub stopped: bool,
}

impl WalkState {
    pub fn bytes(&self) -> Vec<u8> {
        let mut d = Vec::with_capacity(POOL_LEN);
        d.extend_from_slice(&POOL_TAG);
        for key in [self.base, self.quote, self.base_vault, self.quote_vault] {
            d.extend_from_slice(key.as_ref());
        }
        d.extend_from_slice(&self.active.to_le_bytes());
        d.extend_from_slice(&self.price.to_le_bytes());
        d.extend_from_slice(&self.step.to_le_bytes());
        d.extend_from_slice(&self.fee_bps.to_le_bytes());
        d.push(u8::from(self.stopped));
        d
    }

    /// The pool of an account's bytes; `None` for bytes that are not a
    /// pool's.
    pub fn decode(d: &[u8]) -> Option<WalkState> {
        if d.len() != POOL_LEN || d.get(..8) != Some(&POOL_TAG[..]) {
            return None;
        }
        let key = |n: usize| Address::try_from(d.get(8 + 32 * n..40 + 32 * n)?).ok();
        let word = |at: usize| Some(u64::from_le_bytes(d.get(at..at + 8)?.try_into().ok()?));
        Some(WalkState {
            base: key(0)?,
            quote: key(1)?,
            base_vault: key(2)?,
            quote_vault: key(3)?,
            active: u32::from_le_bytes(d.get(136..140)?.try_into().ok()?),
            price: word(140)?,
            step: word(148)?,
            fee_bps: u16::from_le_bytes(d.get(156..158)?.try_into().ok()?),
            stopped: match d.get(158)? {
                0 => false,
                1 => true,
                _ => return None,
            },
        })
    }

    /// The price of bin `bin`; `None` past a u64.
    pub fn price_of(&self, bin: u32) -> Option<u64> {
        self.step
            .checked_mul(u64::from(bin))
            .and_then(|up| self.price.checked_add(up))
    }

    /// The array the price is in.
    pub const fn active_array(&self) -> u32 {
        self.active / BINS
    }
}

/// What a bin holds of the base and of the quote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bin {
    pub base: u64,
    pub quote: u64,
}

/// **An array's account**: its pool, its index, and its bins, bin
/// `index · 8 + j` at `j`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArrayState {
    pub pool: Address,
    pub index: u32,
    pub bins: [Bin; BINS as usize],
}

impl ArrayState {
    pub fn bytes(&self) -> Vec<u8> {
        let mut d = Vec::with_capacity(ARRAY_LEN);
        d.extend_from_slice(&ARRAY_TAG);
        d.extend_from_slice(self.pool.as_ref());
        d.extend_from_slice(&self.index.to_le_bytes());
        for bin in &self.bins {
            d.extend_from_slice(&bin.base.to_le_bytes());
            d.extend_from_slice(&bin.quote.to_le_bytes());
        }
        d
    }

    /// The array of an account's bytes; `None` for bytes that are not an
    /// array's.
    pub fn decode(d: &[u8]) -> Option<ArrayState> {
        if d.len() != ARRAY_LEN || d.get(..8) != Some(&ARRAY_TAG[..]) {
            return None;
        }
        let word = |at: usize| Some(u64::from_le_bytes(d.get(at..at + 8)?.try_into().ok()?));
        let mut bins = [Bin::default(); BINS as usize];
        for (j, bin) in bins.iter_mut().enumerate() {
            *bin = Bin {
                base: word(44 + 16 * j)?,
                quote: word(52 + 16 * j)?,
            };
        }
        Some(ArrayState {
            pool: Address::try_from(d.get(8..40)?).ok()?,
            index: u32::from_le_bytes(d.get(40..44)?.try_into().ok()?),
            bins,
        })
    }
}

/// **A pool to put on a made-up chain**: its address, its account, and
/// what each bin holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkSpec {
    pub key: Address,
    pub state: WalkState,
    /// Each bin that holds something, by its index.
    pub bins: Vec<(u32, Bin)>,
}

impl WalkSpec {
    /// The bin a pool of [`WalkSpec::new`] is at: the middle of array 2.
    pub const ACTIVE: u32 = 20;
    /// What each bin of [`WalkSpec::new`] holds of its side.
    pub const DEPTH: u64 = 1_000_000_000_000;

    /// A pool at `key` of `base` against `quote`, both of the token
    /// program, at 25 basis points, its vaults the pool's own associated
    /// token accounts: at bin [`WalkSpec::ACTIVE`], at a price of one for
    /// bin 0 and a thousandth more each bin, and holding
    /// [`WalkSpec::DEPTH`] of the quote in each bin below the active one,
    /// of the base in each above, and of both in the active one, across
    /// arrays 0 to 4.
    ///
    /// # Panics
    ///
    /// Where a vault's address is not derived: one in 2²⁵⁵.
    pub fn new(key: Address, base: Address, quote: Address) -> WalkSpec {
        let vault = |mint: &Address| {
            pda::ata(&key, &TOKEN_PROGRAM, mint).expect("a vault's address is derived")
        };
        let bins = (0..5 * BINS)
            .map(|i| {
                let bin = Bin {
                    base: if i >= Self::ACTIVE { Self::DEPTH } else { 0 },
                    quote: if i <= Self::ACTIVE { Self::DEPTH } else { 0 },
                };
                (i, bin)
            })
            .collect();
        WalkSpec {
            key,
            state: WalkState {
                base,
                quote,
                base_vault: vault(&base),
                quote_vault: vault(&quote),
                active: Self::ACTIVE,
                price: ONE,
                step: ONE / 1_000,
                fee_bps: 25,
                stopped: false,
            },
            bins,
        }
    }

    /// The same pool, at bin `active`.
    pub fn active(mut self, active: u32) -> WalkSpec {
        self.state.active = active;
        self
    }

    /// The same pool, bin `index` holding `bin`.
    pub fn bin(mut self, index: u32, bin: Bin) -> WalkSpec {
        self.bins.retain(|(i, _)| *i != index);
        self.bins.push((index, bin));
        self
    }

    pub fn fee(mut self, bps: u16) -> WalkSpec {
        self.state.fee_bps = bps;
        self
    }

    pub fn stopped(mut self, stopped: bool) -> WalkSpec {
        self.state.stopped = stopped;
        self
    }

    /// What a pool is opened from.
    pub const fn candidate(&self) -> Candidate {
        Candidate::account(self.key)
    }

    pub fn account(&self) -> Account {
        accounts::account(PROGRAM, self.state.bytes(), LAMPORTS)
    }

    /// The arrays of the pool: every one a swap from its active bin can
    /// name, and every one that holds a bin, each with what its bins hold.
    pub fn arrays(&self) -> Vec<ArrayState> {
        let k = self.state.active_array();
        let mut indexes: Vec<u32> = (k.saturating_sub(KEPT)..=k.saturating_add(KEPT))
            .chain(self.bins.iter().map(|(i, _)| i / BINS))
            .collect();
        indexes.sort_unstable();
        indexes.dedup();
        indexes
            .into_iter()
            .map(|index| {
                let mut bins = [Bin::default(); BINS as usize];
                for (i, bin) in self.bins.iter().filter(|(i, _)| i / BINS == index) {
                    bins[(i % BINS) as usize] = *bin;
                }
                ArrayState {
                    pool: self.key,
                    index,
                    bins,
                }
            })
            .collect()
    }

    /// Puts the pool, its arrays and its two vaults on `chain`, the vaults
    /// holding what the bins hold, and each mint the chain says nothing
    /// of, of the token program. Its address.
    ///
    /// # Panics
    ///
    /// Where an array's address is not derived: one in 2²⁵⁵.
    pub fn put(&self, chain: &mut Chain) -> Address {
        let s = &self.state;
        chain.put(self.key, self.account());
        for array in self.arrays() {
            let key = array_of(&self.key, array.index).expect("an array's address is derived");
            chain.put(key, accounts::account(PROGRAM, array.bytes(), LAMPORTS));
        }
        let held = |side: fn(&Bin) -> u64| {
            self.bins
                .iter()
                .fold(0u64, |sum, (_, bin)| sum.saturating_add(side(bin)))
        };
        for (mint, vault, amount) in [
            (s.base, s.base_vault, held(|bin| bin.base)),
            (s.quote, s.quote_vault, held(|bin| bin.quote)),
        ] {
            chain.put(vault, holding(&mint, &self.key, amount, &TOKEN_PROGRAM));
            chain.put_if_unknown(mint, Mint::spl(6).account());
        }
        self.key
    }
}

impl Venue for KitWalk {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// Its one swap: the first byte of its data.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&[SWAP]]
    }

    /// An array names its pool.
    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        ArrayState::decode(data)
            .filter(|_| role == Role::Array)
            .map(|array| array.pool)
    }

    /// The base and the quote, each with its vault.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let named = pool_state(role, data).map(|s| Named {
            mints: [s.base, s.quote],
            vaults: [Some(s.base_vault), Some(s.quote_vault)],
        });
        wrong::names(self.wrong, named)
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        wrong::trading(self.wrong, pool_state(role, data).map(|s| !s.stopped))
    }

    /// A pool of `mint` as its base and as its quote: none is derived.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        let scans = [BASE_AT, QUOTE_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(POOL_LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec();
        wrong::scan(self.wrong, scans)
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let state = opened_state(at, accounts)?;
        let arrays = kept(&at.pool, state.active_array())?;
        Ok(Arc::new(Opened {
            at: *at,
            state,
            arrays,
            wrong: self.wrong,
            worked: Worked::NONE,
        }))
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            max_impact_bps: 0,
            caps: 0,
            rules: &RULES,
        }
    }
}

/// A pool's account as `open` reads it: a pool's, of two mints.
fn pool_state(role: Role, data: &[u8]) -> Option<WalkState> {
    WalkState::decode(data).filter(|s| role == Role::Pool && s.base != s.quote)
}

/// What `open` reads of a pool: its account, and its two mints.
fn opened_state(at: &Candidate, accounts: &dyn Accounts) -> Result<WalkState, Refusal> {
    let account = accounts.owned(&at.pool, &PROGRAM)?;
    let state =
        WalkState::decode(&account.data).ok_or(Refusal::Degenerate("the account is not a pool"))?;
    if state.base == state.quote {
        return Err(Refusal::Degenerate("the pool's two mints are one"));
    }
    if state.price == 0 || state.fee_bps >= BPS as u16 {
        return Err(Refusal::Degenerate(
            "the pool's price or fee does not price",
        ));
    }
    if at
        .mint
        .is_some_and(|mint| mint != state.base && mint != state.quote)
    {
        return Err(Refusal::Degenerate("the pool is not this mint's"));
    }
    crate::spl_mint(accounts, &state.base)?;
    crate::spl_mint(accounts, &state.quote)?;
    Ok(state)
}

/// The addresses of the arrays a pool whose price is in array `k` keeps:
/// `k` and [`KEPT`] on either side, by index.
fn kept(pool: &Address, k: u32) -> Result<Vec<(u32, Address)>, Refusal> {
    (k.saturating_sub(KEPT)..=k.saturating_add(KEPT))
        .map(|index| {
            array_of(pool, index)
                .map(|key| (index, key))
                .ok_or(Refusal::Degenerate("an array of the pool has no address"))
        })
        .collect()
}

/// A pool, opened: the candidate it was opened as, its account, the
/// arrays it keeps the address of, and what it worked out of them.
#[derive(Debug, Clone)]
struct Opened {
    at: Candidate,
    state: WalkState,
    arrays: Vec<(u32, Address)>,
    wrong: Option<Wrong>,
    worked: Worked<Vec<(Address, ReadArray)>>,
}

/// An array as a walk reads it: none where the chain has none.
type ReadArray = Result<Option<ArrayState>, Refusal>;

impl Opened {
    fn direction(&self, input: &Address) -> Result<Direction, Refusal> {
        self.pair().direction(input).ok_or(Refusal::NotThePool)
    }

    /// The arrays a swap of `direction` names under `walk`, in the order
    /// it walks them: the active one, then on.
    fn arrays(
        &self,
        direction: Direction,
        walk: Walk,
    ) -> impl Iterator<Item = (u32, Address)> + '_ {
        let k = self.state.active_array();
        let count = u32::from(walk.0.min(MAX_ARRAYS));
        (0..count)
            .filter_map(move |n| match direction {
                Direction::Buy => k.checked_add(n),
                Direction::Sell => k.checked_sub(n),
            })
            .filter_map(|index| self.arrays.iter().find(|(kept, _)| *kept == index).copied())
    }

    /// The array of index `index`, at `key`, of the pool.
    fn array(&self, accounts: &dyn Accounts, index: u32, key: Address) -> ReadArray {
        let account = match accounts.get(&key) {
            Held::Present(account) => account,
            Held::Absent => return Ok(None),
            Held::NotHeld => return Err(Refusal::NotHeld(key)),
        };
        Some(account)
            .filter(|account| account.owner == PROGRAM)
            .and_then(|account| ArrayState::decode(&account.data))
            .filter(|array| array.pool == self.at.pool && array.index == index)
            .map(Some)
            .ok_or(Refusal::Degenerate(
                "an array is not the pool's at its place",
            ))
    }

    /// **Walks the bins of a swap of `direction`** from the active one,
    /// over the arrays `walk` lets it name: `visit` is given each bin's
    /// price and what it holds of the output, and says whether to go on.
    /// The bins it stepped through. An array not held is refused with its
    /// address; one not on chain ends the walk.
    fn walk(
        &self,
        direction: Direction,
        walk: Walk,
        accounts: &dyn Accounts,
        mut visit: impl FnMut(u64, u64) -> bool,
    ) -> Result<u16, Refusal> {
        let at = self.state.active % BINS;
        let worked = self.worked.at(accounts);
        let mut turns = 0u16;
        for (index, key) in self.arrays(direction, walk) {
            let read;
            let array = match worked.and_then(|w| w.iter().find(|(at, _)| *at == key)) {
                Some((_, array)) => array,
                None => {
                    read = self.array(accounts, index, key);
                    &read
                }
            };
            let Some(array) = array.as_ref().map_err(Clone::clone)? else {
                break;
            };
            // The bins of the array the way the swap goes: from the
            // active one in its array, from the edge in the others.
            let first = index == self.state.active_array();
            let (start, len) = match direction {
                Direction::Buy if first => (at, BINS - at),
                Direction::Buy => (0, BINS),
                Direction::Sell if first => (at, at + 1),
                Direction::Sell => (BINS - 1, BINS),
            };
            for n in 0..len {
                let j = match direction {
                    Direction::Buy => start + n,
                    Direction::Sell => start - n,
                };
                let bin = array.bins[j as usize];
                let price = index
                    .checked_mul(BINS)
                    .and_then(|edge| self.state.price_of(edge + j));
                let Some(price) = price else {
                    return Ok(turns);
                };
                turns += 1;
                let has = match direction {
                    Direction::Buy => bin.base,
                    Direction::Sell => bin.quote,
                };
                if !visit(price, has) {
                    return Ok(turns);
                }
            }
        }
        Ok(turns)
    }

    fn build(&self, req: &LegReq) -> Result<Leg, Decline> {
        let pair = self.pair();
        if req.pays_another_wallet() && !INFO.pays_another_wallet(&pair, &req.input) {
            return Err(Decline::Recipient("the venue pays only the signer"));
        }
        if req.mode == Mode::ExactOut && !INFO.pins(&pair, &req.input) {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if self.state.stopped {
            return Err(STOPPED.into());
        }
        let no_address = Decline::Layout("a wallet's token account has no address");
        let source = pda::ata(&req.trader, &TOKEN_PROGRAM, &req.input).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &TOKEN_PROGRAM, &req.output).ok_or(no_address)?;
        let mut data = vec![SWAP];
        data.extend_from_slice(&req.amount_in.to_le_bytes());
        data.extend_from_slice(&req.min_out().to_le_bytes());
        let mut metas = vec![
            AccountMeta::new(self.at.pool, false),
            AccountMeta::new(self.state.base_vault, false),
            AccountMeta::new(self.state.quote_vault, false),
            AccountMeta::new(source, false),
            AccountMeta::new(destination, false),
            AccountMeta::new_readonly(req.trader, true),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
        ];
        let direction = self.direction(&req.input)?;
        metas.extend(
            self.arrays(direction, req.walk)
                .map(|(_, key)| AccountMeta::new(key, false)),
        );
        let needs = |address: Address, owner: Address, mint: Address| TokenAccount {
            address,
            owner,
            mint,
            token_program: TOKEN_PROGRAM,
        };
        Ok(Leg {
            swap: Instruction {
                program_id: PROGRAM,
                accounts: metas,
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
                needs(source, req.trader, req.input),
                needs(destination, req.recipient, req.output),
            ],
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: req.walk_steps.map_or(NOT_KNOWN, |turns| {
                COMPUTE_UNITS.saturating_add(BIN_COMPUTE_UNITS.saturating_mul(u32::from(turns)))
            }),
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
        let side = |mint| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        Pair {
            base: side(self.state.base),
            quote: side(self.state.quote),
        }
    }

    /// The arrays a swap of `input` names under `walk`, the active one
    /// first. The vaults are not read.
    fn reads(&self, input: &Address, walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        match self.direction(input) {
            Ok(direction) => self.arrays(direction, walk).map(|(_, key)| key).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let honest = || -> Result<Quoted, Refusal> {
            if q.amount == 0 {
                return Err(Refusal::Degenerate("zero amount"));
            }
            let direction = self.direction(&q.input)?;
            if q.mode == Mode::ExactOut {
                return Err(Refusal::Unsupported("the venue pins no output"));
            }
            if self.state.stopped {
                return Err(STOPPED);
            }
            let fee = math::fee(q.amount, self.state.fee_bps);
            let mut rest = q.amount - fee;
            if rest == 0 {
                return Err(Refusal::NoDepth);
            }
            let mut out = 0u128;
            let one = u128::from(ONE);
            let turns = self.walk(direction, q.walk, q.accounts, |price, has| {
                let (price, has, left) = (u128::from(price), u128::from(has), u128::from(rest));
                // What the rest buys at this bin's price, and what the whole
                // bin costs.
                let (can, whole) = match direction {
                    Direction::Buy => (left * one / price, (has * price).div_ceil(one)),
                    Direction::Sell => (left * price / one, (has * one).div_ceil(price)),
                };
                if can >= has {
                    out += has;
                    // Under the rest: `can ≥ has` is `left ≥` what it costs.
                    rest -= whole as u64;
                } else {
                    out += can;
                    rest = 0;
                }
                rest > 0
            })?;
            let amount = u64::try_from(out).map_err(|_| Refusal::NoDepth)?;
            if rest > 0 || amount == 0 {
                return Err(Refusal::NoDepth);
            }
            Ok(Quoted {
                amount,
                fee_amount: fee,
                fee_mint: q.input,
                walk_steps: Some(turns),
            })
        };
        wrong::quote(self.wrong, q.mode, honest())
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let direction = self.direction(&q.input)?;
        if self.state.stopped {
            return Err(STOPPED);
        }
        let exact_in = Query {
            mode: Mode::ExactIn,
            ..*q
        };
        if wrong::spot_by_depth(self.wrong, || self.quote(&exact_in).err()) {
            return Err(Refusal::NoDepth);
        }
        let mut first = None;
        self.walk(direction, q.walk, q.accounts, |price, has| {
            if has > 0 {
                first = Some(price);
            }
            has == 0
        })?;
        let price = u128::from(first.ok_or(Refusal::NoDepth)?);
        let kept = u128::from(BPS - u64::from(wrong::spot_fee(self.wrong, self.state.fee_bps)));
        let (one, whole) = (u128::from(ONE), u128::from(BPS));
        Ok(match (direction, q.mode) {
            (Direction::Buy, Mode::ExactIn) => math::up(q.amount, one * kept, price * whole),
            (Direction::Buy, Mode::ExactOut) => math::down(q.amount, price * whole, one * kept),
            (Direction::Sell, Mode::ExactIn) => math::up(q.amount, price * kept, one * whole),
            (Direction::Sell, Mode::ExactOut) => math::down(q.amount, one * whole, price * kept),
        })
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let pair = self.pair();
        if pair.other(&req.input).map(|side| side.mint) != Some(req.output) {
            return Err(Decline::Layout("the mints are not the pool's"));
        }
        let vaults = [self.state.base_vault, self.state.quote_vault];
        wrong::leg(self.wrong, req, &vaults, |req| self.build(req))
    }

    /// The pool at its new state, the addresses of its arrays kept while
    /// its price is in the same array.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        let reopened = || -> Result<Arc<dyn Pool>, Refusal> {
            let state = opened_state(&self.at, accounts)?;
            let arrays = if state.active_array() == self.state.active_array() {
                self.arrays.clone()
            } else {
                kept(&self.at.pool, state.active_array())?
            };
            Ok(Arc::new(Opened {
                at: self.at,
                state,
                arrays,
                wrong: self.wrong,
                worked: Worked::NONE,
            }))
        };
        Some(reopened())
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| {
            [Direction::Buy, Direction::Sell]
                .into_iter()
                .flat_map(|direction| self.arrays(direction, Walk::WIDEST))
                .map(|(index, key)| (key, self.array(accounts, index, key)))
                .collect()
        });
    }

    fn prepared_bytes(&self) -> u64 {
        self.worked.value().map_or(0, |arrays| {
            (arrays.len() * size_of::<(Address, ReadArray)>()) as u64
        })
    }
}
