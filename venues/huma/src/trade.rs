//! **The two instructions of a swap**, and the one that opens a lender's
//! account at the program before a first withdrawal.
//!
//! ```text
//! deposit          @0, USDC: u64 @8, commitment: string @16, renewed: u8
//! instant_withdraw @0, tokens: u64 @8, most fee: u64 @16
//! ```
//!
//! Neither carries a least output.

use dad_token::address::{ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM, TOKEN_PROGRAM};
use dad_token::pda;
use dad_venue::{AccountMeta, Address, Instruction};
use dad_venue_jup_earn::trade::Fixed as Market;
use dad_venue_juplend::program::{MARKET, MARKET_PROGRAM};

use crate::program::{
    instruction, Mode, DEPLOYMENT_STATE_SEED, HUMA_CONFIG, LENDER_STATE_SEED, POOL_AUTHORITY,
    POOL_CONFIG, POOL_STATE, PROGRAM, USDC, VAULT,
};

pub const AMOUNT_IN_AT: u16 = 8;

/// What a deposit that is not locked for a time says, which earns none of
/// the points a lock does.
const NO_COMMITMENT: &[u8] = b"NO_COMMITMENT";

/// **Where a withdrawal takes from what the pool's account lacks**: the
/// deployment, its state, the market it lends on, and the pool's account
/// of the market's token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub deployment: Address,
    pub state: Address,
    pub market: Market,
    pub shares: Address,
}

impl Source {
    /// The source `deployment` is, that lends on `market`.
    pub fn of(deployment: Address, market: Market) -> Option<Source> {
        let state = pda::find(&[DEPLOYMENT_STATE_SEED, deployment.as_ref()], &PROGRAM)?;
        Some(Source {
            deployment,
            state: state.0,
            shares: pda::ata(&POOL_AUTHORITY, &market.token_program, &market.share)?,
            market,
        })
    }
}

/// The account the program keeps of `trader` as a lender of `mode`.
pub fn lender_state(mode: &Mode, trader: &Address) -> Option<Address> {
    let seeds = [LENDER_STATE_SEED, mode.key.as_ref(), trader.as_ref()];
    pda::find(&seeds, &PROGRAM).map(|(at, _)| at)
}

fn write(key: Address) -> AccountMeta {
    AccountMeta::new(key, false)
}

fn read(key: Address) -> AccountMeta {
    AccountMeta::new_readonly(key, false)
}

/// **`amount` of USDC deposited** by `trader`, from `source` into
/// `destination`.
pub fn deposit(
    mode: &Mode,
    trader: Address,
    [source, destination]: [Address; 2],
    amount: u64,
) -> Instruction {
    let mut data = instruction::DEPOSIT.to_vec();
    data.extend(amount.to_le_bytes());
    data.extend((NO_COMMITMENT.len() as u32).to_le_bytes());
    data.extend(NO_COMMITMENT);
    data.push(0);
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new_readonly(trader, true),
            read(HUMA_CONFIG),
            read(POOL_CONFIG),
            write(POOL_STATE),
            read(mode.key),
            write(mode.mint),
            read(POOL_AUTHORITY),
            read(USDC),
            write(VAULT),
            write(source),
            write(destination),
            read(TOKEN_PROGRAM),
            read(TOKEN_PROGRAM),
        ],
        data,
    }
}

/// The accounts of a withdrawal that are not the pool's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Withdrawal {
    pub trader: Address,
    /// The trader's [`lender_state`].
    pub lender: Address,
    pub source: Address,
    pub destination: Address,
    /// The fee's account, and the lending market's.
    pub treasury: Address,
    pub market_vault: Address,
}

/// **`amount` of the mode's token withdrawn at once.**
pub fn withdraw(mode: &Mode, from: &Source, who: &Withdrawal, amount: u64) -> Instruction {
    let market = &from.market;
    let mut data = instruction::INSTANT_WITHDRAW.to_vec();
    data.extend(amount.to_le_bytes());
    // No limit on the fee: a swap's is on what it pays.
    data.extend(u64::MAX.to_le_bytes());
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new(who.trader, true),
            read(HUMA_CONFIG),
            read(POOL_CONFIG),
            write(POOL_STATE),
            read(mode.key),
            write(mode.mint),
            read(from.deployment),
            write(from.state),
            write(who.lender),
            read(USDC),
            write(POOL_AUTHORITY),
            write(VAULT),
            write(who.destination),
            write(who.treasury),
            write(who.source),
            read(TOKEN_PROGRAM),
            read(TOKEN_PROGRAM),
            // The market's own, for a withdrawal that takes from it.
            write(from.shares),
            read(dad_venue_jup_earn::program::ADMIN),
            write(market.lending),
            write(market.share),
            write(market.reserve),
            write(market.position),
            read(market.rate_model),
            write(who.market_vault),
            write(MARKET),
            write(MARKET_PROGRAM),
            read(market.rewards),
            read(ASSOCIATED_TOKEN_PROGRAM),
            read(SYSTEM_PROGRAM),
            read(dad_venue_jup_earn::program::PROGRAM),
        ],
        data,
    }
}

/// **`trader`'s account as a lender of `mode`, created** at `lender`, at
/// `payer`'s cost. `tokens` is the trader's account of the mode's token.
pub fn create_lender(
    mode: &Mode,
    [payer, trader]: [Address; 2],
    lender: Address,
    tokens: Address,
) -> Instruction {
    Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new(payer, true),
            AccountMeta::new(trader, true),
            read(HUMA_CONFIG),
            read(POOL_CONFIG),
            read(POOL_STATE),
            read(mode.key),
            read(mode.mint),
            write(lender),
            write(tokens),
            read(TOKEN_PROGRAM),
            read(ASSOCIATED_TOKEN_PROGRAM),
            read(SYSTEM_PROGRAM),
        ],
        data: instruction::CREATE_LENDER.to_vec(),
    }
}
