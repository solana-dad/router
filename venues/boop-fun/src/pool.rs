//! **A curve, opened**: what its account said when it was written. A quote
//! prices on it and reads the program's config for its pause; a leg reads
//! the config too, and derives nothing a curve did not keep: the curve's
//! three vaults are derived once, when it is opened.

use std::sync::Arc;

use dad_token::account::TOKEN_ACCOUNT_LEN;
use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::{pda, rent};
use dad_venue::{
    Accounts, Address, Clock, Decline, Held, Info, Leg, LegReq, Mode, Moved, Pair, Pool, Query,
    Quoted, Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{Config, CurveState, Status};
use crate::price::{at_rate, Curve, Trade, BPS};
use crate::program::{self, Derived, CONFIG, PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a trade is declared at**, every address the program derives in it
/// counted at its first try: what its instruction burnt at most on the
/// recorded curves, both ways, from a lamport to past the target, and a few
/// hundredths more. Measured (the most, in units): a buy 32,725, a sale
/// 28,848. Neither counts the creation of a token account, which the
/// assembler makes first.
pub const BUY_COMPUTE_UNITS: u32 = 34_000;
pub const SELL_COMPUTE_UNITS: u32 = 30_000;

/// **What each try beyond the first adds**: the program finds an address as
/// the chain derives it, from bump 255 down, and the runtime charges it for
/// each one tried. Every trade derives the coin's curve and its three
/// vaults, and a sale the seller's token account too: a coin whose
/// addresses are ten tries away burns 15,000 units more than one whose
/// addresses are the first.
pub const COMPUTE_UNITS_A_TRY: u32 = 1_500;

/// What a coin's first buy burns besides: the program makes the curve's fee
/// vault in it (5,471 measured).
pub const FEE_VAULT_COMPUTE_UNITS: u32 = 5_600;
/// And besides that, where another wallet pays the vault's rent ahead of
/// the buy: the transfer, and a vault made where lamports are (1,619
/// measured).
pub const FEE_VAULT_PAID_AHEAD_COMPUTE_UNITS: u32 = 1_700;

const GRADUATED: Refusal =
    Refusal::Inactive("the curve reached its graduation target: it no longer trades");
const PAUSED: Refusal = Refusal::Inactive("the program's config pauses every trade");

/// A curve, opened.
///
/// # What a curve keeps across its states
///
/// The curve's three vaults, derived from its coin when it is first
/// opened: a curve opened again ([`Pool::reopen`]) carries them over while
/// its account names the same coin, and derives nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoopPool {
    key: Address,
    state: CurveState,
    status: Status,
    curve: Curve,
    /// The curve's token vault, SOL vault and fee vault, and the tries of
    /// their derivation.
    derived: Derived,
    base: Side,
    quote: Side,
    /// The config's pause, as it is refused, where the caller's accounts
    /// stand.
    worked: Worked<Result<Config, Refusal>>,
}

impl BoopPool {
    /// **The curve at `key`, from what `accounts` hold of it**: its account
    /// and its coin's mint. What [`dad_venue::Venue::open`] opens, as its
    /// own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<BoopPool, Refusal> {
        BoopPool::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&BoopPool>,
    ) -> Result<BoopPool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = CurveState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a curve"))?;
        let status = Status::of(state.status).ok_or(Refusal::Unsupported(
            "a status of the curve this module does not know",
        ))?;
        if !matches!(state.damping_term, 30 | 31) {
            return Err(Refusal::Unsupported(
                "a formula of the curve this module does not price",
            ));
        }
        let curve = Curve::new(
            state.damping_term,
            state.virtual_sol_reserves,
            state.virtual_token_reserves,
            state.sol_reserves,
            state.token_reserves,
            state.graduation_target,
            state.swap_fee_bps,
        )
        .ok_or(Refusal::Degenerate(
            "the curve's fee is the whole trade, or its virtual reserves are not the program's",
        ))?;
        let derived = match kept.filter(|kept| kept.state.mint == state.mint) {
            Some(kept) => kept.derived,
            None => program::derived(&state.mint)
                .filter(|derived| derived.curve == key)
                .ok_or(Refusal::Degenerate("the curve is not its coin's"))?,
        };
        // Every coin of the program is a mint of the token program.
        if kept.is_none() {
            let mint = accounts.account(&state.mint)?;
            if mint.owner != TOKEN_PROGRAM {
                return Err(Refusal::Unsupported(
                    "a coin that is not a mint of the token program",
                ));
            }
        }
        Ok(BoopPool {
            key,
            status,
            curve,
            derived,
            base: Side {
                mint: state.mint,
                token_program: TOKEN_PROGRAM,
                native: false,
            },
            // The curve is paid in the trader's own lamports.
            quote: Side {
                mint: WRAPPED_SOL_MINT,
                token_program: TOKEN_PROGRAM,
                native: true,
            },
            state,
            worked: Worked::NONE,
        })
    }

    /// The curve's account, as it was opened.
    pub const fn state(&self) -> &CurveState {
        &self.state
    }

    /// The curve's numbers, as it was opened.
    pub const fn curve(&self) -> &Curve {
        &self.curve
    }

    /// `true` for a buy: SOL goes in.
    fn buys(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.quote.mint {
            Ok(true)
        } else if *input == self.base.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// The config, as the program reads it.
    fn read_config(accounts: &dyn Accounts) -> Result<Config, Refusal> {
        Config::decode(&accounts.owned(&CONFIG, &PROGRAM)?.data)
            .ok_or(Refusal::Degenerate("the program's config does not read"))
    }

    fn config(&self, accounts: &dyn Accounts) -> Result<Config, Refusal> {
        match self.worked.at(accounts) {
            Some(config) => config.clone(),
            None => Self::read_config(accounts),
        }
    }

    /// What refuses every trade whatever its amount, in the contract's
    /// order: zero, the mint, the curve's status, the config's pause.
    fn way(&self, q: &Query<'_>) -> Result<bool, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let buy = self.buys(&q.input)?;
        if self.status != Status::Trading {
            return Err(GRADUATED);
        }
        if self.config(q.accounts)?.is_paused {
            return Err(PAUSED);
        }
        Ok(buy)
    }

    /// **The trade of an exact-in query**, as the program prices it: what
    /// it pays, what it takes (less than the amount where a buy fills the
    /// curve) and its fee.
    pub fn traded(&self, q: &Query<'_>) -> Result<Trade, Refusal> {
        let buy = self.way(q)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        if buy {
            self.curve.buy(q.amount)
        } else {
            self.curve.sell(q.amount)
        }
        .ok_or(Refusal::NoDepth)
    }

    /// **The rent a buy takes for the curve's fee vault**, which the program
    /// makes in the first buy of a coin and charges its buyer. Nothing
    /// where the vault is there, or where the caller does not hold it and
    /// the curve holds lamports: it was bought from. The rent at the highest
    /// rate where neither is known.
    fn fee_vault_rent(&self, accounts: &dyn Accounts) -> Result<u64, Decline> {
        let missing = match accounts.get(&self.derived.vaults[2]) {
            Held::Present(_) => false,
            Held::Absent => true,
            Held::NotHeld => self.curve.sol_reserves == 0,
        };
        if !missing {
            return Ok(0);
        }
        let rate = rent::rate_or_ceiling(accounts).map_err(|why| Decline::Layout(why.reason()))?;
        Ok(rent::exempt(TOKEN_ACCOUNT_LEN, rate))
    }

    /// The spot answer of a query ([`Pool::at_spot`]), and whether it is a
    /// buy.
    fn spot(&self, q: &Query<'_>) -> Result<(u64, bool), Refusal> {
        let buy = self.way(q)?;
        // Nothing to trade that way at any amount: a curve with no room
        // left to buy into, or with no lamports to pay a sale.
        if (buy && self.curve.room() == 0) || (!buy && self.curve.sol_reserves == 0) {
            return Err(Refusal::NoDepth);
        }
        let (n, d) = self.curve.rate(buy, true).ok_or(Refusal::NoDepth)?;
        let answer = match q.mode {
            Mode::ExactIn => at_rate(q.amount, &n, &d, true),
            Mode::ExactOut => at_rate(q.amount, &d, &n, false),
        }
        .ok_or(Refusal::NoDepth)?;
        Ok((answer, buy))
    }
}

/// **The minimum a buy writes for the request's `min`**, where the program
/// takes `takes` of `amount`: the program holds a buy that fills its curve to
/// its minimum scaled by what it took, `⌊min_written · takes / amount⌋`, so
/// the leg writes `⌈min · amount / takes⌉`, which that floor brings back to
/// `min` exactly. The request's own where the whole amount is taken.
fn written_min(min: u64, amount: u64, takes: u64) -> Result<u64, Decline> {
    if takes >= amount || takes == 0 {
        return Ok(min);
    }
    let scaled = (u128::from(min) * u128::from(amount)).div_ceil(u128::from(takes));
    u64::try_from(scaled).map_err(|_| {
        Decline::Layout("the minimum of a buy that fills its curve, scaled, is past a u64")
    })
}

impl Pool for BoopPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn moved(&self) -> Moved {
        match self.status {
            Status::Trading => Moved::Unsaid,
            Status::Graduated if self.state.status < CurveState::PROVISIONED => Moved::Waits,
            Status::Graduated => Moved::Landed {
                raised: self.state.graduation_target,
            },
        }
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The coin is the base and SOL the quote.
    fn pair(&self) -> Pair {
        Pair {
            base: self.base,
            quote: self.quote,
        }
    }

    /// A sale pays the seller out of the curve's SOL vault, an account of
    /// the System program, which the `swap` program holds never to go
    /// down: a sale is sent alone, as the program's own instruction.
    fn debits_a_system_account(&self, input: &Address) -> bool {
        *input == self.base.mint
    }

    /// A buy that comes to fill the curve takes part of its input, and the
    /// program scales the minimum down with it: whole when it was built, it
    /// can land on a curve others bought of, and pay less than its minimum.
    /// A sale is held to its own.
    fn requires_swap_program(&self, input: &Address, _mode: Mode) -> bool {
        *input == self.quote.mint
    }

    /// The program's config, for its pause.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![CONFIG]
    }

    /// A buy past what fills the curve is refused (`no_depth`): the program
    /// would take only part of its input, which a quote has no field for.
    /// [`BoopPool::traded`] prices it, with what it takes.
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let trade = self.traded(q)?;
        if trade.takes < q.amount {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount: trade.amount,
            fee_amount: trade.fee,
            fee_mint: WRAPPED_SOL_MINT,
            walk_steps: None,
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.spot(q).map(|(answer, _)| answer)
    }

    /// **The small-trade bound**:
    ///
    /// - a buy: what the fee's floor leaves of a lamport, `(L · f) mod 10⁴`
    ///   ten-thousandths of one for `L` lamports, at the curve's rate
    ///   before its fee, rounded up, and a token for the floors of the
    ///   tokens held before and after;
    /// - a sale: two lamports, one for the floor of the lamports after it
    ///   and one for the fee's;
    /// - nothing for an amount of the output, which the program pins on
    ///   neither side.
    ///
    /// Nothing where there is no answer.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode == Mode::ExactOut {
            return 0;
        }
        let Ok((_, buy)) = self.spot(q) else {
            return 0;
        };
        if !buy {
            return 2;
        }
        let kept = u128::from(q.amount) * u128::from(self.curve.fee_bps) % BPS;
        let fee = self
            .curve
            .rate(true, false)
            .and_then(|(n, d)| at_rate(kept as u64, &n, &d.scale(BPS)?, true))
            .unwrap_or(0);
        fee.saturating_add(1)
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let buy = if req.input == self.quote.mint && req.output == self.base.mint {
            true
        } else if req.input == self.base.mint && req.output == self.quote.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the curve's"));
        };
        // What the program cannot do, from the descriptor, before anything
        // is read.
        if req.pays_another_wallet() && !INFO.pays_another_wallet(&self.pair(), &req.input) {
            return Err(Decline::Recipient(
                "a sale's lamports are the signer's own: no account is named for another wallet",
            ));
        }
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        let config = Self::read_config(accounts)?;
        if self.status != Status::Trading {
            return Err(Decline::Layout(
                "the curve reached its graduation target: it no longer trades",
            ));
        }
        if config.is_paused {
            return Err(Decline::Layout("the program's config pauses every trade"));
        }
        let no_address = Decline::Layout("an address of the trade cannot be derived");
        let (trader_token_account, bump) =
            pda::ata_with_bump(&req.trader, &TOKEN_PROGRAM, &self.base.mint)
                .ok_or(no_address.clone())?;
        let recipient_token_account =
            pda::ata(&req.recipient, &TOKEN_PROGRAM, &self.base.mint).ok_or(no_address)?;
        let [curve_vault, sol_vault, fees_vault] = self.derived.vaults;
        let a = trade::Accounts {
            mint: self.base.mint,
            curve: self.key,
            curve_vault,
            sol_vault,
            fees_vault,
            trader: req.trader,
            trader_token_account,
            destination: if buy {
                recipient_token_account
            } else {
                req.trader
            },
        };
        // A buy that fills the curve leaves the rest of its lamports with
        // the trader: a route that holds its source to the whole input
        // would refuse it, so such a leg names no place for its input.
        let takes = match self.traded(&Query {
            accounts,
            clock,
            input: req.input,
            amount: req.amount_in,
            mode: Mode::ExactIn,
            walk: req.walk,
        }) {
            Ok(trade) => trade.takes,
            Err(Refusal::NotHeld(key)) => return Err(Decline::NotHeld(key)),
            Err(Refusal::Absent(key)) => return Err(Decline::Absent(key)),
            Err(_) => req.amount_in,
        };
        let whole = takes >= req.amount_in;
        let swap = if buy {
            trade::buy(
                &a,
                req.amount_in,
                written_min(req.min_out(), req.amount_in, takes)?,
            )
        } else {
            trade::sell(&a, req.amount_in, req.min_out())
        };
        // The buyer pays the fee vault's rent; where another wallet pays the
        // transaction, it sends the rent to the vault's address ahead of
        // the buy, and the program asks the buyer for nothing.
        let payer_rent = if buy {
            self.fee_vault_rent(accounts)?
        } else {
            0
        };
        let mut compute_units = if buy {
            BUY_COMPUTE_UNITS + COMPUTE_UNITS_A_TRY * self.derived.tries
        } else {
            SELL_COMPUTE_UNITS + COMPUTE_UNITS_A_TRY * (self.derived.tries + program::beyond(bump))
        };
        let mut before = Vec::new();
        if payer_rent > 0 {
            compute_units += FEE_VAULT_COMPUTE_UNITS;
            if req.payer != req.trader {
                // Lamports sent to a vault that is there would be lost.
                if accounts.get(&fees_vault) == Held::NotHeld {
                    return Err(Decline::NotHeld(fees_vault));
                }
                before.push(trade::send(&req.payer, &fees_vault, payer_rent));
                compute_units += FEE_VAULT_PAID_AHEAD_COMPUTE_UNITS;
            }
        }
        let coin = |address: Address, owner: Address| TokenAccount {
            address,
            owner,
            mint: self.base.mint,
            token_program: TOKEN_PROGRAM,
        };
        Ok(Leg {
            swap,
            amount_in_at: whole.then_some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            // SOL is the trader's own lamports on a buy, and the
            // recipient's on a sale.
            source: if buy {
                req.trader
            } else {
                trader_token_account
            },
            destination: a.destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            rent_ahead: if before.is_empty() { 0 } else { payer_rent },
            before,
            token_accounts: vec![if buy {
                coin(recipient_token_account, req.recipient)
            } else {
                coin(trader_token_account, req.trader)
            }],
            payer_rent,
            compute_units,
        })
    }

    /// The curve as its account is now, its vaults kept.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            BoopPool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The config's pause, which is all a quote reads beside the curve.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, Self::read_config);
    }
}
