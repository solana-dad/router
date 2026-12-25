//! The SPL stake pool program as a protocol module: SOL for a pool's token,
//! and back out of the pool's reserve, at what the pool counts its stake to
//! be worth.
//!
//! Three deploys of one build trade: the program's own, declared here, and
//! Sanctum's two, `dad-venue-sanctum-single` (pools of one validator) and
//! `dad-venue-sanctum-multi`, which declare theirs over this crate
//! ([`Deploy`]).
//!
//! Modules: [`program`] (addresses, the first byte of each instruction),
//! [`accounts`] (the pool and the list of its validators, decoded
//! without panicking), [`price`] (what a swap pays), [`trade`] (the two
//! instructions). [`OpenPool`] is an opened pool that quotes and builds.
//!
//! # What the program supports
//!
//! - `DepositSolWithSlippage`, SOL in and the pool's token out, and
//!   `WithdrawSolWithSlippage`, the other way: input pinned, so an exact-out
//!   quote is `unsupported` and an exact-out leg is declined
//!   (`exact_out_shape`).
//! - The SOL is native both ways. A deposit pays the token account it
//!   names: a leg may pay another wallet. A withdrawal pays who trades.
//! - A swap creates no account.
//!
//! # Pricing
//!
//! - The pool's lamports over its tokens, both its account's own counts,
//!   less a fee each way ([`price`]). A swap moves the two together: it has
//!   no impact, and the rate rises once an epoch, with the stake's rewards.
//! - A deposit's fee is minted to the pool's manager but for its referrer's
//!   part. A leg names the account it pays as its referrer, as the
//!   program's own client does, so that part is the trader's. The program
//!   does not count it against a least output: such a pool's deposits are
//!   `DepositSol`, which carries none, and the pool goes only through the
//!   `swap` program ([`dad_venue::Pool::requires_swap_program`]).
//! - A withdrawal is paid from the reserve: what the pool counts, less what
//!   the list of its validators counts at stake. The reserve's account is
//!   not read: what someone sent it is not quoted.
//! - Where the account of the pool's fees is closed or frozen, a withdrawal
//!   is charged none, and a deposit that has a fee to mint cannot run.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads none.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate with its fee,
//!   rounded once outward; no trade is paid more.
//!
//! # Limits
//!
//! - Not opened: wrong program, kind or length.
//! - `inactive`: a pool that has not counted its stake this epoch (anyone
//!   can have it do so), a way that wants the signature of the pool's
//!   authority, a Token-2022 mint its issuer has paused.
//! - `unsupported`: a mint that withholds a fee on transfers.
//! - `no_depth`: an amount that pays nothing, a withdrawal of more than the
//!   reserve has.
//! - The list of validators is not declared to the feed ([`watch`]), and a
//!   withdrawal's depth is by the list as it was last read: the first
//!   minutes of an epoch rewrite a list of hundreds of kilobytes over a
//!   thousand times in seconds, which a feed's queue does not hold.
//! - Deposits and withdrawals of stake accounts are not swaps, and are not
//!   built.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::row::{MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::OpenPool;

use accounts::StakePool;
use program::{instruction, PROGRAM, STAKE_PROGRAM};

/// **One deploy of the program**: its own numbers. Everything else is the
/// same bytes on each.
#[derive(Debug)]
pub struct Deploy {
    /// Its number, names, program, image and the builds it was proved on.
    pub info: &'static Info,
}

/// The program's own deploy: what a registry is handed.
pub static MODULE: Deploy = Deploy { info: &INFO };

static INFO: Info = Info {
    id: VenueId(144),
    name: "SplStakePool",
    label: "SPL Stake Pool",
    aliases: &[],
    program: PROGRAM,
    image: IMAGE,
    also_loads: &ALSO_LOADS,
    kind: Kind::Curve,
    inverse: Inverse::Numeric,
    pins_output: PINS_NONE,
    signer_bound_output: PAYS_WHO,
    watch: &watch(PROGRAM),
    proved: &[build(PROGRAM, 469_669_929), STAKE_BUILD],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// The length of each deploy's program-data account.
pub const IMAGE: Image = Image::Upgradeable(1_080_509);

/// A withdrawal calls the Stake program.
pub const ALSO_LOADS: [(Address, Image); 1] = [(STAKE_PROGRAM, Image::Upgradeable(212_101))];

/// The program pins no output: nothing to invert.
pub const PINS_NONE: PinsOutput = PinsOutput {
    buy: false,
    sell: false,
};

/// Measured by running the program (conformance point 4).
pub const PAYS_WHO: SignerBound = SignerBound::NEITHER;

/// The one build the three deploys run, as deployed at `slot`.
pub const fn build(program: Address, slot: u64) -> ProgramBuild {
    ProgramBuild::new(
        program,
        "40ff077967f1616ea2e14088dbb13c918a93f185ea1a60f87b8025f198f844c7",
        slot,
    )
}

/// The Stake program the cases ran.
pub const STAKE_BUILD: ProgramBuild = ProgramBuild::new(
    STAKE_PROGRAM,
    "3d2d39c596ce8be2d47816b4ee5db9fc759d80fde54b08c930ad0b6daed64c2c",
    443_232_000,
);

/// What a deploy watches: its pools' accounts, by owner, first byte and
/// length. Not the lists of their validators, for what they weigh at the
/// start of an epoch.
pub const fn watch(program: Address) -> [Watch; 1] {
    [Watch {
        owner: program,
        role: Role::Pool,
        prefix: &[accounts::POOL_TYPE],
        len: Some(StakePool::LEN),
    }]
}

/// Where the minimum sits in each instruction: a real minimum, which the
/// `swap` program may write a leg's floor into.
const fn rule(kind: [u8; 1]) -> FloorRule {
    FloorRule {
        disc_len: 1,
        disc: [kind[0], 0, 0, 0, 0, 0, 0, 0],
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::MIN_OUT_AT,
    }
}

static RULES: [FloorRule; 2] = [rule(instruction::DEPOSIT), rule(instruction::WITHDRAW)];

/// A pool's account as `open` reads its bytes, with no other account.
fn pool_state(role: Role, data: &[u8]) -> Option<StakePool> {
    let state = StakePool::decode(data).filter(|_| role == Role::Pool)?;
    (state.mint != WRAPPED_SOL_MINT).then_some(state)
}

impl Venue for Deploy {
    fn info(&self) -> &'static Info {
        self.info
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &instruction::DEPOSIT,
            &instruction::WITHDRAW,
            &instruction::DEPOSIT_UNBOUND,
            &instruction::WITHDRAW_UNBOUND,
        ]
    }

    /// The account names its token; the other side is SOL, which is at its
    /// validators and in its reserve.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.mint, WRAPPED_SOL_MINT],
            vaults: [None, None],
        })
    }

    /// A pool whose authorities must sign both ways does not trade until
    /// its account is written again.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data)
            .map(|state| state.deposit_authority.is_none() || state.withdraw_authority.is_none())
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        vec![Scan {
            program: self.info.program,
            len: Some(StakePool::LEN as u32),
            at: (StakePool::MINT_AT as u16, mint.to_bytes()),
        }]
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        // A deploy is a `static`: the pools it opens borrow it for good.
        OpenPool::at(self.info, at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // A swap has no impact, and no pair of vaults to read one from.
            max_impact_bps: 0,
            caps: 0,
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
