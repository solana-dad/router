//! Raydium CLMM as a protocol module: concentrated liquidity, priced by
//! walking the initialized ticks of the pool's tick arrays.
//!
//! A pool names its mints, vaults, fee config and observation account. Tick
//! arrays live at addresses derived from the pool, found through the bitmap in
//! the pool's account and its extension. They are accounts of the swap
//! instruction, so how many a leg names is the caller's choice
//! ([`dad_venue::Walk`]), and the quote walks exactly those.
//!
//! Modules: [`program`] (address, seeds, discriminators), [`accounts`] (pool,
//! fee config, tick array, bitmap extension, scan of initialized arrays),
//! [`tick`] (tick to price), [`price`] (the swap loop), [`trade`] (the
//! instruction). [`Clmm`] is an opened pool that quotes and builds.
//!
//! [`Concentrated`] is the module of a program of this layout: this
//! program's ([`MODULE`]), or one built from its source, which names its
//! own declaration and what its build reads differently (where its pools
//! say their fee, tick arrays in a dynamic layout, reads for a swap priced
//! on chain). Its decoder is [`decode::Decoder`], under its own identity.
//!
//! # Pricing
//!
//! - A Token-2022 transfer fee is priced as the program's `swap_v2` moves it,
//!   by the schedule at the clock's epoch, on input and output alike.
//! - A leg names the tick arrays the caller holds, in swap order, then the
//!   pool's bitmap extension, writable (a swap can clear a bit there). One
//!   instruction works whether or not the extension exists or the caller
//!   holds it.
//!
//! # Guarantees
//!
//! - After [`dad_venue::Pool::work_out`], quotes and spot answers read no
//!   account.
//! - A leg's limits are the request's own ([`dad_venue::LegReq::min_out`],
//!   [`dad_venue::LegReq::max_in`]).
//! - Spot price ([`price::Spot`]): the worth of an amount at the price the next
//!   atom trades at, found by running the quote's own loop for a swap of no
//!   size to its first trading turn, at that turn's fee. With a fixed fee no
//!   swap is paid more. With the dynamic fee, a swap walking toward the
//!   reference inside the filter period is charged less at each group and can
//!   be paid up to `(10⁶ − config) / (10⁶ − first) − 1` more: at most 11.1%,
//!   when the first turn is at the 10% cap and the config rate near zero.
//!
//! # Limits
//!
//! - Not priced: exact-out on a pool that takes its fee from the output
//!   ([`dad_venue::Pool::quotes_exact_out`]).
//! - No quote and no leg where the extension address holds an account the
//!   program would refuse (another owner, or the program's own of the wrong
//!   length).

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
#[cfg(any(test, feature = "count"))]
pub mod count;
pub mod decode;
mod kept;
mod laid;
mod pool;
mod prepared;
pub mod price;
pub mod program;
pub mod tick;
pub mod trade;
mod worked;

use std::sync::Arc;

use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::{Clmm, ARRAYS_MOST};

use accounts::{FeeLayout, PoolState, TickArray};
use program::{account, instruction, MEMO_PROGRAM, PROGRAM};

/// **A module of concentrated pools of this program's layout**: this
/// program's own ([`MODULE`]), or one built from its source, which says
/// here what its build reads differently. Everything else, the walk, the
/// quote, the leg and the compute it declares, is this crate's for both.
#[derive(Debug, Clone, Copy)]
pub struct Concentrated {
    /// What the module declares: its number, names and program.
    pub info: &'static Info,
    /// Where its pools say how they charge their fee.
    pub fee: FeeLayout,
    /// Its tick arrays in the dynamic layout, where it has them.
    pub dynamic_arrays: Option<DynamicArrays>,
    /// Whether its pools hand a swap priced on chain their reads
    /// ([`Pool::jit`]): a tick's net at a fixed place of a fixed array.
    pub jit: bool,
    /// Whether its `swap_v2` pins an output whose mint withholds a transfer
    /// fee. An older build holds the output asked for to what the pool
    /// sends, which is more by the fee, and refuses every such swap.
    pub pins_withheld_output: bool,
    /// Whether a router lists its pools once at its start
    /// ([`Venue::census`]): a build of few pools, most trading seldom.
    pub census: bool,
    /// What its build burns more than this program's does.
    pub more: MoreUnits,
}

/// **What a build's swap burns more than this program's**, declared on
/// each leg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoreUnits {
    /// Once a swap.
    pub swap: u32,
    /// A turn of its loop.
    pub turn: u32,
    /// A tick array it steps to.
    pub array: u32,
}

impl MoreUnits {
    /// Nothing more.
    pub const NONE: MoreUnits = MoreUnits {
        swap: 0,
        turn: 0,
        array: 0,
    };
}

/// **Tick arrays in the dynamic layout** ([`accounts::TickArray::decode_as`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynamicArrays {
    /// The first eight bytes of such an array.
    pub discriminator: [u8; 8],
    /// What a turn burns more when its tick is in such an array than the
    /// fixed-array budget declares, declared on each.
    pub turn_units: u32,
}

impl Concentrated {
    /// The program the module's pools are accounts of.
    pub(crate) fn program(&self) -> Address {
        self.info.program
    }

    /// A pool's account, its fee read as the program lays it out.
    pub(crate) fn pool_state(&self, data: &[u8]) -> Option<PoolState> {
        PoolState::decode_as(data, self.fee)
    }

    /// A tick array, in either layout the program has.
    pub(crate) fn tick_array<'a>(&self, data: &'a [u8]) -> Option<TickArray<'a>> {
        TickArray::decode_as(data, self.dynamic_arrays.map(|d| d.discriminator))
    }
}

/// The module's one value: what a registry is handed.
pub static MODULE: Concentrated = Concentrated {
    info: &INFO,
    fee: FeeLayout::Config,
    dynamic_arrays: None,
    jit: true,
    pins_withheld_output: true,
    census: false,
    more: MoreUnits::NONE,
};

static INFO: Info = Info {
    id: VenueId(4),
    name: "RaydiumClmm",
    label: "Raydium CLMM",
    aliases: &["RaydiumCL", "RaydiumCLMM", "clmm"],
    program: PROGRAM,
    image: Image::Upgradeable(1_700_205),
    also_loads: &[(MEMO_PROGRAM, Image::Account(74_800))],
    kind: Kind::Walk,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::POOL_STATE,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::AMM_CONFIG,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &account::TICK_ARRAY_STATE,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &account::TICK_ARRAY_BITMAP_EXTENSION,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &account::OBSERVATION_STATE,
            len: None,
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "5409ba8fb81f957149f1a3d203140ce65d62acf45695ffe0ac9bfaf7f6d95cc2",
        459_932_378,
    )],
    // What a list of venues says of it: a quote walks the pool's tick arrays.
    words: dad_venue::Words {
        depth: Some("tick_walk"),
        split: None,
        exact_out: None,
        aliases: None,
    },
};

/// `swap_v2` with the input pinned: its second amount is a real minimum of
/// the output. With the output pinned the same bytes are the ceiling of
/// the input: no rule.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: instruction::SWAP_V2,
    data_len: trade::DATA_LEN as u16,
    mode_off: trade::MODE_AT,
    mode_val: trade::MODE_EXACT_IN,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::SECOND_AMOUNT_AT,
}];

impl Venue for Concentrated {
    fn info(&self) -> &'static Info {
        self.info
    }

    /// The program's swaps: `swap` and `swap_v2`.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP, &instruction::SWAP_V2]
    }

    /// Token 0, the pool's base, and token 1, each with its vault. The
    /// pool prices on its price and its arrays and reads neither vault:
    /// they are the accounts its leg names, which hold its tokens.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = self.pool_state(data).filter(|_| role == Role::Pool)?;
        Some(Named {
            mints: [state.token_mint_0, state.token_mint_1],
            vaults: [Some(state.token_vault_0), Some(state.token_vault_1)],
        })
    }

    /// A status that disables swaps stops the pool; a time it opens at
    /// does not.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        let state = self.pool_state(data).filter(|_| role == Role::Pool)?;
        Some(state.status & PoolState::SWAP_DISABLED == 0)
    }

    /// A fork keeps configs of its own: none are known here.
    fn tiers(&self, a: &Address, b: &Address) -> Vec<Candidate> {
        if self.program() != PROGRAM {
            return Vec::new();
        }
        program::tiers(a, b).map(Candidate::account).collect()
    }

    /// No pool is derived: a mint is found as a pool's token 0 or its
    /// token 1.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::MINT_0_AT, PoolState::MINT_1_AT]
            .map(|at| Scan {
                program: self.program(),
                len: None,
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// A tick array and the bitmap extension name their pool right after
    /// their discriminator.
    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        (role == Role::Array)
            .then(|| accounts::pool_of(data))
            .flatten()
    }

    fn census(&self) -> bool {
        self.census
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        Clmm::open(*self, at.pool, accounts, None).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
