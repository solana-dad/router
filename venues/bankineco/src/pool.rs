//! **A vault, opened**: its prices, its fees and its limits, as its
//! account said them when it was written. A quote reads the tranches of a
//! vault that has some, what the vault holds of the asset, and a
//! Token-2022 mint (what its transfers do), once for a state that stands
//! ([`Pool::work_out`]); a leg reads nothing and derives the trader's two
//! token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::mint::{movable_fee, token_program_of, MintOf};
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{Tranches, Vault, DECIMALS};
use crate::price::{Filled, Rate, Way};
use crate::program::{beyond, Kept, PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a swap is declared at**: over a fifth above the most the bench
/// measured on every recorded vault at every size, 33,022 units, besides
/// the program's search for four token accounts (the vault's, the fee
/// vault's, the trader's two): 1,500 for each address it tries beyond the
/// first, as measured on sixty wallets. Measured on the build of slot
/// 476,035,109; the one of 486,624,278 burns less, 30,061 at most.
const COMPUTE_UNITS: u32 = 40_000;
const COMPUTE_UNITS_A_TRY: u32 = 1_800;

/// How old the asset's price may be on a vault that does not say.
const A_DAY: i64 = 86_400;

const HALTED: &str = "the vault's circuit breaker is on";
const STALE: &str = "the asset's price is too old";
const NO_RATE: &str = "the vault has no price for a swap this way";
const FULL: &str = "the vault lets no more out for now";
const TRANSFER_FEE: &str = "a mint that withholds a fee on transfers";

/// **What a vault's quotes read**, each as it is refused: whether each
/// mint is one the module prices, the value of the vault's shares, and
/// what it holds of the asset.
#[derive(Debug, Clone)]
struct Read {
    mints: Result<(), Refusal>,
    worth: Result<u64, Refusal>,
    held: Result<u64, Refusal>,
}

/// A vault, opened.
///
/// # What a vault keeps across its states
///
/// The token programs of its two mints, read once, and the addresses of
/// what the program keeps of it, derived once: a vault opened again
/// ([`Pool::reopen`]) carries them over, its mints being written once.
#[derive(Debug, Clone)]
pub struct StarVault {
    key: Address,
    state: Vault,
    share: Side,
    asset: Side,
    kept: Kept,
    worked: Worked<Read>,
}

impl StarVault {
    /// **The vault at `key`, from what `accounts` hold of it**: its own
    /// account and its two mints. What [`dad_venue::Venue::open`] opens,
    /// as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<StarVault, Refusal> {
        StarVault::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        before: Option<&StarVault>,
    ) -> Result<StarVault, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = Vault::decode(&account.data).ok_or(Refusal::Degenerate(
            "the account is not a vault with a base asset",
        ))?;
        if state.share == state.asset {
            return Err(Refusal::Degenerate("the vault's two mints are one"));
        }
        if [state.share_decimals, state.asset_decimals] != [DECIMALS; 2] {
            return Err(Refusal::Unsupported("a mint of other than six decimals"));
        }
        let same = |before: &&StarVault| {
            [before.share.mint, before.asset.mint] == [state.share, state.asset]
        };
        let (share, asset, kept) = match before.filter(same) {
            Some(before) => (before.share, before.asset, before.kept),
            None => {
                let side = |mint| -> Result<Side, Refusal> {
                    Ok(Side {
                        mint,
                        token_program: token_program_of(accounts, &mint)?,
                        native: false,
                    })
                };
                let asset = side(state.asset)?;
                let kept = Kept::of(&key, &asset).ok_or(Refusal::Degenerate(
                    "an address of the vault cannot be derived",
                ))?;
                (side(state.share)?, asset, kept)
            }
        };
        Ok(StarVault {
            key,
            state,
            share,
            asset,
            kept,
            worked: Worked::NONE,
        })
    }

    /// The vault's account, as it was opened.
    pub fn state(&self) -> &Vault {
        &self.state
    }

    /// A mint the module prices: one that is not paused, and moves whole
    /// with no program called on the transfer.
    fn priced(accounts: &dyn Accounts, side: &Side) -> Result<(), Refusal> {
        if side.token_program == TOKEN_PROGRAM {
            return Ok(());
        }
        let mint = accounts.owned(&side.mint, &side.token_program)?;
        match movable_fee(&mint.data, MintOf::Pool)?.filter(|fee| fee.charges(None)) {
            Some(_) => Err(Refusal::Unsupported(TRANSFER_FEE)),
            None => Ok(()),
        }
    }

    /// What the vault's shares are worth together: its value, less its
    /// tranches'.
    fn worth(&self, accounts: &dyn Accounts) -> Result<u64, Refusal> {
        if !self.state.tranched {
            return Ok(self.state.value);
        }
        let account = accounts.owned(&self.kept.tranches, &PROGRAM)?;
        let tranches = Tranches::decode(&account.data)
            .filter(|tranches| tranches.vault == self.key)
            .ok_or(Refusal::Degenerate("the vault's tranches are not its own"))?;
        self.state
            .value
            .checked_sub(tranches.junior)
            .and_then(|value| value.checked_sub(tranches.senior))
            .ok_or(Refusal::Inactive(NO_RATE))
    }

    /// What the vault holds of the asset: a token account of its mint, not
    /// frozen.
    fn held(&self, accounts: &dyn Accounts) -> Result<u64, Refusal> {
        let asset = &self.asset;
        let account = accounts.owned(&self.kept.vault_asset, &asset.token_program)?;
        let account = token_account::decode(&account.data, &asset.token_program)
            .filter(|account| account.mint == asset.mint)
            .ok_or(Refusal::Degenerate(
                "the vault's account is not one of its asset",
            ))?;
        if account.frozen {
            return Err(Refusal::Inactive("the vault's account is frozen"));
        }
        Ok(account.amount)
    }

    fn read(&self, accounts: &dyn Accounts) -> Read {
        Read {
            mints: Self::priced(accounts, &self.share)
                .and_then(|()| Self::priced(accounts, &self.asset)),
            worth: self.worth(accounts),
            held: self.held(accounts),
        }
    }

    fn way(&self, input: &Address) -> Result<Way, Refusal> {
        if *input == self.asset.mint {
            Ok(Way::Deposit)
        } else if *input == self.share.mint {
            Ok(Way::Withdraw)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// Whether the vault swaps at `clock`: not halted, its price not too
    /// old.
    fn runs(&self, clock: &Clock) -> Result<(), Refusal> {
        if self.state.halted {
            return Err(Refusal::Inactive(HALTED));
        }
        let most = match self.state.stale_after {
            said @ 1.. => said,
            _ => A_DAY,
        };
        if clock.unix_timestamp.saturating_sub(self.state.priced_at) >= most {
            return Err(Refusal::Inactive(STALE));
        }
        Ok(())
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, the vault's state, the mints, the price, what the vault
    /// holds.
    fn meet(&self, q: &Query<'_>) -> Result<(Way, Rate, u64), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let way = self.way(&q.input)?;
        self.runs(q.clock)?;
        let read;
        let read = match self.worked.at(q.accounts) {
            Some(read) => read,
            None => {
                read = self.read(q.accounts);
                &read
            }
        };
        read.mints.clone()?;
        let state = &self.state;
        let fee = match way {
            Way::Deposit => state.mint_fee_bps,
            Way::Withdraw => state.burn_fee_bps,
        };
        let worth = read.worth.clone()?;
        let rate = Rate::new(way, state.price, state.shares, worth, fee)
            .ok_or(Refusal::Inactive(NO_RATE))?;
        Ok((way, rate, read.held.clone()?))
    }

    /// Whether the vault takes a swap of `filled`: what it holds and what
    /// it lets out in a while, one way, and its most value the other.
    fn takes(&self, way: Way, filled: &Filled, held: u64, now: i64) -> Result<(), Refusal> {
        let state = &self.state;
        match way {
            Way::Deposit => {
                let value = state
                    .value
                    .checked_add(filled.value)
                    .ok_or(Refusal::NoDepth)?;
                if state.most_value != 0 && value > state.most_value {
                    return Err(Refusal::NoDepth);
                }
            }
            Way::Withdraw => {
                if filled.out > held {
                    return Err(Refusal::NoDepth);
                }
                let limit = &state.limit;
                let over = i128::from(now) - i128::from(limit.start) >= i128::from(limit.seconds);
                let used = if over { 0 } else { limit.used };
                if limit.most != 0 && used.saturating_add(filled.value) > limit.most {
                    return Err(Refusal::Inactive(FULL));
                }
            }
        }
        Ok(())
    }
}

impl Pool for StarVault {
    /// No instruction of the program carries a least output.
    fn requires_swap_program(&self, _input: &Address, _mode: Mode) -> bool {
        true
    }

    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: self.share,
            quote: self.asset,
        }
    }

    /// The vault's account of the asset, the tranches of a vault that has
    /// some, and each Token-2022 mint (what its transfers do).
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut reads = vec![self.kept.vault_asset];
        if self.state.tranched {
            reads.push(self.kept.tranches);
        }
        for side in [&self.share, &self.asset] {
            if side.token_program != TOKEN_PROGRAM {
                reads.push(side.mint);
            }
        }
        reads
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let (way, rate, held) = self.meet(q)?;
        // The program has no pinned output: nothing to price that way.
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let filled = rate.filled(q.amount).ok_or(Refusal::NoDepth)?;
        self.takes(way, &filled, held, q.clock.unix_timestamp)?;
        Ok(Quoted {
            amount: filled.out,
            fee_amount: filled.fee,
            fee_mint: match way {
                Way::Deposit => self.share.mint,
                Way::Withdraw => self.asset.mint,
            },
            walk_steps: None,
        })
    }

    /// Refused as a quote is for the vault's state, never for the amount
    /// or the mode: `no_depth` where a withdrawal finds the vault empty.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let (way, rate, held) = self.meet(q)?;
        if way == Way::Withdraw && held == 0 {
            return Err(Refusal::NoDepth);
        }
        rate.at_spot(q.amount, q.mode == Mode::ExactIn)
            .ok_or(Refusal::NoDepth)
    }

    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode == Mode::ExactOut || self.at_spot(q).is_err() {
            return 0;
        }
        self.meet(q).map_or(0, |(_, rate, _)| rate.beats_spot_by())
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            StarVault::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The mints, the tranches and the vault's holding, which are all a
    /// quote reads.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let (way, gives, receives) =
            if req.input == self.asset.mint && req.output == self.share.mint {
                (Way::Deposit, self.asset, self.share)
            } else if req.input == self.share.mint && req.output == self.asset.mint {
                (Way::Withdraw, self.share, self.asset)
            } else {
                return Err(Decline::Layout("the mints are not the pool's"));
            };
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if req.recipient != req.trader {
            return Err(Decline::Recipient(
                "the program pays the trader's own account",
            ));
        }
        self.runs(clock)?;
        let account = |side: &Side| {
            pda::ata_with_bump(&req.trader, &side.token_program, &side.mint)
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let (trader_asset, first) = account(&self.asset)?;
        let (trader_share, second) = account(&self.share)?;
        let swap = trade::swap(
            &trade::Accounts {
                vault: self.key,
                kept: self.kept,
                tranched: self.state.tranched,
                asset: self.asset,
                share: self.share,
                trader: req.trader,
                trader_asset,
                trader_share,
            },
            way,
            req.amount_in,
        );
        let (source, destination) = match way {
            Way::Deposit => (trader_asset, trader_share),
            Way::Withdraw => (trader_share, trader_asset),
        };
        let needs = |address: Address, side: &Side| TokenAccount {
            address,
            owner: req.trader,
            mint: side.mint,
            token_program: side.token_program,
        };
        let tries = self.kept.tries + beyond(first) + beyond(second);
        Ok(Leg {
            swap,
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: gives.token_program,
            output_token_program: receives.token_program,
            before: Vec::new(),
            token_accounts: vec![needs(source, &gives), needs(destination, &receives)],
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS + COMPUTE_UNITS_A_TRY * tries,
        })
    }
}
