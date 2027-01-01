//! **A pool, opened**: what its account and its two vaults said when it
//! was opened. A quote reads both vaults, the pool's two share accounts,
//! both token vaults and the protocol's account of the input, and a
//! vault's share mint where the vault does not count its shares, once for
//! a state that stands ([`Pool::work_out`]); a leg reads nothing and
//! derives the wallets' two token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::{account as token_account, mint as token_mint, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Reading,
    Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{Curve, DepegKind, PoolState, Vault};
use crate::price::{self, Share, Swap, BASE_CACHE_EXPIRES};
use crate::program::{PROGRAM, VAULT_PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a swap is declared at**: a model of what the instruction
/// burns, measured on the venue's programs ([`DammV1Pool::compute_units`]).
///
/// On a constant product the burn is the two calls to the vault program
/// and the transfers, and moves by a few thousand units at most: the
/// number is over the most of it, 83,231 with vaults up to 65,536 times
/// as full as the recorded ones. Measured, as the numbers below, on the
/// build of slot 468,782,174; the one of 485,053,726 burns less, 71,978.
const CONSTANT_PRODUCT_COMPUTE_UNITS: u32 = 86_000;
/// On a stable curve each part is over what it measures at its worst,
/// whatever the other: each turn of Newton's method, for the invariant
/// and for the balance a swap leaves, costs more as the numbers grow
/// with the vaults, 6,292 at most; past 7,500 a turn, a swap burnt
/// 76,449 at most.
const STABLE_COMPUTE_UNITS: u32 = 80_000;
const STABLE_TURN_COMPUTE_UNITS: u32 = 7_500;

/// **The most what reaches the trader falls short of what the program
/// holds the minimum against**: what the pool's reserve of the output
/// released ([`Swap::released`]) is what the trader receives or one atom
/// more. A leg writes a minimum above zero this much higher, so that no
/// swap the program runs pays under the request's minimum.
pub const RELEASED_PAST_PAID: u64 = 1;

const DISABLED: &str = "the pool is disabled";
const NOT_OPEN_YET: &str = "the pool is not open yet";
const UNSETTLED: &str = "a stable curve so out of balance that its Newton's method does not \
                         settle: the program's swap runs out of compute";
const EXPIRED: &str = "the price the depeg pool caches has expired: the program refreshes it from \
                       its stake pool, which this module does not price";

/// What the pool keeps of one of its vaults: the addresses the vault
/// names, which a vault never changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Kept {
    mint: Address,
    vault: Address,
    token_vault: Address,
    lp_mint: Address,
    /// The pool's token account of the vault's shares.
    pool_lp: Address,
    /// The protocol's token account of this side's mint.
    protocol_fee: Address,
}

impl Kept {
    fn of(
        accounts: &dyn Accounts,
        mint: Address,
        vault: Address,
        pool_lp: Address,
        protocol_fee: Address,
    ) -> Result<Kept, Refusal> {
        let account = accounts.owned(&vault, &VAULT_PROGRAM)?;
        let state = Vault::decode(&account.data)
            .ok_or(Refusal::Degenerate("a vault of the pool does not read"))?;
        if state.token_mint != mint {
            return Err(Refusal::Degenerate(
                "a vault of the pool is of another mint",
            ));
        }
        Ok(Kept {
            mint,
            vault,
            token_vault: state.token_vault,
            lp_mint: state.lp_mint,
            pool_lp,
            protocol_fee,
        })
    }

    fn trade_side(&self) -> trade::Side {
        trade::Side {
            vault: self.vault,
            token_vault: self.token_vault,
            lp_mint: self.lp_mint,
            pool_lp: self.pool_lp,
        }
    }
}

/// One side of the pool as the caller holds it now: the pool's share of
/// its vault, and what the vault's token account holds.
struct Held {
    share: Share,
    /// All the vault holds, the locked profit in it.
    total: u64,
    /// What the vault's token account holds: the most a withdrawal pays.
    idle: u64,
}

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// Nothing derived: the pool's account names its vaults, its share
/// accounts and the protocol's accounts, and each vault names its token
/// account and its share mint. A pool opened again ([`Pool::reopen`]) is
/// the pool opened from what the accounts hold now, and neither derives
/// an address.
#[derive(Debug, Clone)]
pub struct DammV1Pool {
    key: Address,
    /// The mint the pool was found from, where it was.
    found_from: Option<Address>,
    state: PoolState,
    a: Kept,
    b: Kept,
    /// What its quotes read of each side, token A's first, where the
    /// caller's accounts stand.
    worked: Worked<Box<[Read; 2]>>,
}

/// **What a quote reads of one side**, each part as it is refused.
#[derive(Debug, Clone)]
struct Read {
    vault: Result<Vault, Refusal>,
    rest: Result<Rest, Refusal>,
    /// What the protocol's account of the mint holds.
    protocol: Result<u64, Refusal>,
}

/// What it reads of a side after its vault.
#[derive(Debug, Clone, Copy)]
struct Rest {
    /// The vault's shares.
    supply: u64,
    /// The pool's of them.
    pool_lp: u64,
    /// What the vault's token account holds.
    idle: u64,
}

impl DammV1Pool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account and its two vaults. `found_from` is the mint it was found
    /// from, which must be one of its own. What
    /// [`dad_venue::Venue::open`] opens, as its own type, for a caller that
    /// asks it what the contract does not.
    pub fn at(
        key: Address,
        found_from: Option<Address>,
        accounts: &dyn Accounts,
    ) -> Result<DammV1Pool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if state.token_a_mint == state.token_b_mint || state.a_vault == state.b_vault {
            return Err(Refusal::Degenerate("the pool's two sides are one"));
        }
        if found_from.is_some_and(|mint| mint != state.token_a_mint && mint != state.token_b_mint) {
            return Err(Refusal::Degenerate(
                "the pool is not of the mint it was found from",
            ));
        }
        if state.activation_type > 1 {
            return Err(Refusal::Unsupported(
                "a kind of activation point this module does not know",
            ));
        }
        let fees = &state.fees;
        let divides = |numerator: u64, denominator: u64| {
            numerator == 0 || (denominator != 0 && numerator <= denominator)
        };
        if !divides(fees.trade_numerator, fees.trade_denominator)
            || !divides(fees.protocol_numerator, fees.protocol_denominator)
        {
            return Err(Refusal::Degenerate(
                "the pool's fees are past the whole, or over nothing",
            ));
        }
        let a = Kept::of(
            accounts,
            state.token_a_mint,
            state.a_vault,
            state.a_vault_lp,
            state.protocol_token_a_fee,
        )?;
        let b = Kept::of(
            accounts,
            state.token_b_mint,
            state.b_vault,
            state.b_vault_lp,
            state.protocol_token_b_fee,
        )?;
        Ok(DammV1Pool {
            key,
            found_from,
            state,
            a,
            b,
            worked: Worked::NONE,
        })
    }

    /// The pool's account as it was opened.
    pub fn state(&self) -> &PoolState {
        &self.state
    }

    /// The two sides of a swap that gives `input`: the one it goes into
    /// and the one it comes out of, and whether the input is token A.
    fn way(&self, input: &Address) -> Result<(&Kept, &Kept, bool), Refusal> {
        if *input == self.a.mint {
            Ok((&self.a, &self.b, true))
        } else if *input == self.b.mint {
            Ok((&self.b, &self.a, false))
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// Whether the pool swaps at `clock`: it is enabled, the point it
    /// opens at has come, and a depeg pool's cached price has not
    /// expired. The program reads the clock's seconds unsigned.
    fn swaps_at(&self, clock: &Clock) -> Result<(), Refusal> {
        let state = &self.state;
        if !state.enabled {
            return Err(Refusal::Inactive(DISABLED));
        }
        let now = clock.unix_timestamp.cast_unsigned();
        let point = match state.activation_type {
            0 => clock.slot,
            _ => now,
        };
        if point < state.activation_point {
            return Err(Refusal::Inactive(NOT_OPEN_YET));
        }
        if let Curve::Stable(stable) = &state.curve {
            let depeg = &stable.depeg;
            if depeg.kind != DepegKind::None
                && now > depeg.base_cache_updated.saturating_add(BASE_CACHE_EXPIRES)
            {
                return Err(Refusal::Unsupported(EXPIRED));
            }
        }
        Ok(())
    }

    /// The side of token A (`a`) or of token B at `now`, as it was worked
    /// out or as it reads: its vault, the vault's token account, and the
    /// pool's share account. The vault's shares
    /// are priced over its own count of them where it keeps one, and over
    /// its share mint's supply where it does not: a share burnt outside
    /// the vault leaves the mint's supply and stays in the count.
    /// `deposits` is whether the swap deposits into it: the program takes
    /// no deposit into a vault that is disabled, and withdraws from one.
    fn held(
        &self,
        read: Reading<'_, Box<[Read; 2]>>,
        a: bool,
        now: u64,
        deposits: bool,
    ) -> Result<Held, Refusal> {
        let side = if a { &self.a } else { &self.b };
        let worked = read.worked.map(|sides| &sides[usize::from(!a)]);
        let vault = match worked {
            Some(worked) => worked.vault.clone()?,
            None => Self::vault_of(read.accounts, side)?,
        };
        if deposits && vault.enabled == 0 {
            return Err(Refusal::Inactive("the vault of the input is disabled"));
        }
        let unlocked = vault.unlocked(now).ok_or(Refusal::Inactive(
            "the clock is before a vault's last report, or the vault holds less than it keeps \
             locked",
        ))?;
        let rest = match worked {
            Some(worked) => worked.rest.clone()?,
            None => Self::rest_of(read.accounts, side, &vault)?,
        };
        Ok(Held {
            share: Share {
                pool_lp: rest.pool_lp,
                unlocked,
                supply: rest.supply,
            },
            total: vault.total_amount,
            idle: rest.idle,
        })
    }

    /// The vault of a side, which names what it did when the pool was
    /// opened.
    fn vault_of(accounts: &dyn Accounts, side: &Kept) -> Result<Vault, Refusal> {
        let vault = accounts.owned(&side.vault, &VAULT_PROGRAM)?;
        let vault = Vault::decode(&vault.data)
            .ok_or(Refusal::Degenerate("a vault of the pool does not read"))?;
        if vault.lp_mint != side.lp_mint || vault.token_vault != side.token_vault {
            return Err(Refusal::Degenerate(
                "a vault of the pool names other accounts than it did",
            ));
        }
        Ok(vault)
    }

    /// What a quote reads of a side after its `vault`.
    fn rest_of(accounts: &dyn Accounts, side: &Kept, vault: &Vault) -> Result<Rest, Refusal> {
        let supply = match vault.lp_supply {
            Some(counted) => counted,
            None => {
                let mint = accounts.owned(&side.lp_mint, &TOKEN_PROGRAM)?;
                token_mint::supply(&mint.data)?
            }
        };
        let pool_lp = Self::token_account(accounts, &side.pool_lp, &side.lp_mint)?;
        let token_vault = Self::token_account(accounts, &side.token_vault, &side.mint)?;
        if token_vault.frozen {
            return Err(Refusal::Inactive("a vault's token account is frozen"));
        }
        Ok(Rest {
            supply,
            pool_lp: pool_lp.amount,
            idle: token_vault.amount,
        })
    }

    /// What the protocol's account of a side's mint holds: one that is not
    /// frozen.
    fn protocol_of(accounts: &dyn Accounts, side: &Kept) -> Result<u64, Refusal> {
        let protocol = Self::token_account(accounts, &side.protocol_fee, &side.mint)?;
        if protocol.frozen {
            return Err(Refusal::Inactive(
                "the protocol's account of the input is frozen",
            ));
        }
        Ok(protocol.amount)
    }

    /// What a quote reads of `side`, as `accounts` hold it.
    fn side_of(accounts: &dyn Accounts, side: &Kept) -> Read {
        let vault = Self::vault_of(accounts, side);
        Read {
            // A quote refused for the vault does not come to the rest.
            rest: match &vault {
                Ok(vault) => Self::rest_of(accounts, side, vault),
                Err(refusal) => Err(refusal.clone()),
            },
            vault,
            protocol: Self::protocol_of(accounts, side),
        }
    }

    /// A token account of the token program, of `mint`.
    fn token_account(
        accounts: &dyn Accounts,
        key: &Address,
        mint: &Address,
    ) -> Result<token_account::TokenAccount, Refusal> {
        let account = accounts.owned(key, &TOKEN_PROGRAM)?;
        let account = token_account::decode(&account.data, &TOKEN_PROGRAM).ok_or(
            Refusal::Degenerate("an account of the pool is not a token account"),
        )?;
        if account.mint != *mint {
            return Err(Refusal::Degenerate(
                "an account of the pool is of another mint",
            ));
        }
        Ok(account)
    }

    /// What a quote of `q` reads, the pool's state allowing it: the two
    /// sides, whether the input is token A, and the protocol's account of
    /// the input holds, which must not be frozen.
    fn quoted(&self, q: &Query<'_>) -> Result<(Held, Held, bool, u64), Refusal> {
        let (gives, _, a_to_b) = self.way(&q.input)?;
        self.swaps_at(q.clock)?;
        let now = q.clock.unix_timestamp.cast_unsigned();
        let read = self.worked.read(q.accounts);
        let input = self.held(read, a_to_b, now, true)?;
        let output = self.held(read, !a_to_b, now, false)?;
        let protocol = match read.worked {
            Some(sides) => sides[usize::from(!a_to_b)].protocol.clone()?,
            None => Self::protocol_of(q.accounts, gives)?,
        };
        Ok((input, output, a_to_b, protocol))
    }

    /// **The swap of a query, priced whole**: the fee and the protocol's
    /// part of it, what goes into the input's vault and what the curve
    /// priced, what comes out.
    pub fn swap(&self, q: &Query<'_>) -> Result<Swap, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported(
                "the program has no swap that pins its output",
            ));
        }
        let (input, output, a_to_b, protocol) = self.quoted(q)?;
        let swap = price::exact_in(
            q.amount,
            &self.state.fees,
            &self.state.curve,
            a_to_b,
            &input.share,
            &output.share,
        )
        .ok_or(Refusal::NoDepth)?;
        if !swap.invariant_settled {
            return Err(Refusal::Unsupported(UNSETTLED));
        }
        // A balance the swap's own amount leaves the loop of no settling:
        // the amount, not the pool, has no swap.
        if !swap.settled {
            return Err(Refusal::NoDepth);
        }
        // What the program then moves must fit where it goes, and the
        // withdrawal is paid out of what the vault's token account holds.
        let fits = swap.output > 0
            && swap.output <= output.idle
            && input.total.checked_add(swap.deposit).is_some()
            && input.idle.checked_add(swap.deposit).is_some()
            && protocol.checked_add(swap.protocol_fee).is_some();
        if !fits {
            return Err(Refusal::NoDepth);
        }
        Ok(swap)
    }

    /// **The reserves a swap is priced on at `clock`**: what the pool's
    /// shares of each vault are worth, token A's first. Not what the
    /// vaults hold, which is every pool's of their mint.
    pub fn tracked_reserves(
        &self,
        accounts: &dyn Accounts,
        clock: &Clock,
    ) -> Result<(u64, u64), Refusal> {
        let now = clock.unix_timestamp.cast_unsigned();
        let read = self.worked.read(accounts);
        let a = self.held(read, true, now, false)?;
        let b = self.held(read, false, now, false)?;
        let reserve = |held: &Held| held.share.reserve().ok_or(Refusal::NoDepth);
        Ok((reserve(&a)?, reserve(&b)?))
    }

    /// **What a swap on this pool is declared at**, by its curve and, on
    /// a stable one, the turns its Newton's method takes
    /// ([`Swap::turns`]): 86,000 units on a constant product; on a stable
    /// curve 80,000 and 7,500 a turn.
    ///
    /// Measured on the venue's programs, on the recorded pools and on
    /// states written over them with either side's share cut down to a
    /// 1,200,000th and both vaults up to 65,536 times as full: a swap on
    /// a constant product burnt 83,231 units at most, and one on a stable
    /// curve, depeg or not, 210,518, taking twenty-two turns at most. A
    /// turn cost 6,292 units at most between two swaps on one state two
    /// turns apart or more, and a swap burnt 76,449 at most past 7,500 a
    /// turn: each part covers its own. A curve so out of balance that a
    /// loop does not settle takes all its 256 turns, and its swap is
    /// declared past what a transaction has, as the program burns: it
    /// runs out of compute.
    pub const fn compute_units(&self, turns: u16) -> u32 {
        match self.state.curve {
            Curve::ConstantProduct => CONSTANT_PRODUCT_COMPUTE_UNITS,
            Curve::Stable(_) => STABLE_COMPUTE_UNITS
                .saturating_add(STABLE_TURN_COMPUTE_UNITS.saturating_mul(turns as u32)),
        }
    }
}

/// **The minimum a leg writes for the request's `min_out`**: zero as it
/// is, which the program takes; any other `min_out` and
/// [`RELEASED_PAST_PAID`] more, as the program holds it against what the
/// reserve released and not against what the trader receives. A request
/// at exactly what a swap pays is then refused where the reserve
/// released no more than that; one an atom under it always runs.
pub const fn written_minimum(min_out: u64) -> u64 {
    if min_out == 0 {
        0
    } else {
        min_out.saturating_add(RELEASED_PAST_PAID)
    }
}

impl Pool for DammV1Pool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// Token A is the base and token B the quote: the program's own
    /// order. Both are SPL tokens, as the vault program takes no other.
    fn pair(&self) -> Pair {
        let side = |mint: Address| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            // Both sides are token accounts: SOL is traded wrapped.
            native: false,
        };
        Pair {
            base: side(self.a.mint),
            quote: side(self.b.mint),
        }
    }

    /// Both vaults, their token accounts and their share mints, the
    /// pool's two share accounts, and the protocol's account of the
    /// input. A quote reads a share mint only where its vault does not
    /// count its shares.
    fn reads(&self, input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let protocol = if *input == self.b.mint {
            self.b.protocol_fee
        } else {
            self.a.protocol_fee
        };
        vec![
            self.a.vault,
            self.b.vault,
            self.a.token_vault,
            self.b.token_vault,
            self.a.lp_mint,
            self.b.lp_mint,
            self.a.pool_lp,
            self.b.pool_lp,
            protocol,
        ]
    }

    /// Both vaults, their token accounts and their share mints: every pool
    /// of a mint reads its vault, and another pool's swap moves what the
    /// vault holds and its shares together, leaving what this pool's
    /// shares are worth but for a unit's rounding. The pool's two share
    /// accounts, which its own swaps write, are its own.
    fn shared(&self, key: &Address) -> bool {
        [
            self.a.vault,
            self.b.vault,
            self.a.token_vault,
            self.b.token_vault,
            self.a.lp_mint,
            self.b.lp_mint,
        ]
        .contains(key)
    }

    /// The fee stated is the trade fee, of the input: the protocol's part
    /// and the pool's together.
    /// [`DammV1Pool::tracked_reserves`]: its account names no token account
    /// that is its own.
    fn reserves(&self, accounts: &dyn Accounts, clock: &Clock) -> Option<[u64; 2]> {
        let (a, b) = self.tracked_reserves(accounts, clock).ok()?;
        Some([a, b])
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.swap(q).map(|swap| Quoted {
            amount: swap.output,
            fee_amount: swap.trade_fee,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    /// **What `q.amount` is worth at the pool's price before a swap moves
    /// it** ([`price::at_spot`]): the rate of the two reserves, or of the
    /// stable curve where it stands, and the trade fee's fraction, taken
    /// whole and rounded once. It reads what a quote reads and is refused
    /// as a quote is for the pool's state; never for the amount but zero,
    /// and never for the mode. An answer past a u64 is [`u64::MAX`].
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let (input, output, a_to_b, _) = self.quoted(q)?;
        price::at_spot(
            q.amount,
            &self.state.fees,
            &self.state.curve,
            a_to_b,
            &input.share,
            &output.share,
            q.mode == Mode::ExactIn,
        )
        .map_err(|why| match why {
            price::NoSpot::NoRate => Refusal::NoDepth,
            price::NoSpot::Unsettled => Refusal::Unsupported(UNSETTLED),
        })
    }

    /// **The small-trade bound** ([`price::small_trade_bound`]): what the
    /// program's fee, rounded down, leaves a swap of `q.amount` over the
    /// fee's fraction, at the rate; nothing where a constant product's
    /// slope covers it. Nothing for an amount of the output: the program
    /// pins none. Nothing where there is no answer.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode == Mode::ExactOut || q.amount == 0 {
            return 0;
        }
        let Ok((input, output, a_to_b, _)) = self.quoted(q) else {
            return 0;
        };
        price::small_trade_bound(
            q.amount,
            &self.state.fees,
            &self.state.curve,
            a_to_b,
            &input.share,
            &output.share,
        )
        .unwrap_or(0)
    }

    /// The pool as its accounts are now ([`DammV1Pool`]).
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            DammV1Pool::at(self.key, self.found_from, accounts)
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// What a quote reads of each side: its vault, the pool's share of it,
    /// its token account and the protocol's. A vault of a pool's mint can
    /// have shares whose mint is the pool's other one: its supply, where
    /// the vault does not count them, is then a supply of the pair.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        let mints = [self.a.mint, self.b.mint];
        let work = |accounts: &dyn Accounts| {
            Box::new([&self.a, &self.b].map(|side| Self::side_of(accounts, side)))
        };
        let of_supply = [&self.a, &self.b]
            .iter()
            .any(|side| mints.contains(&side.lp_mint));
        self.worked = if of_supply {
            Worked::out_with_supply(accounts, work)
        } else {
            Worked::out(accounts, work)
        };
    }

    /// What it worked out of its two sides.
    fn prepared_bytes(&self) -> u64 {
        let sides = self.worked.value().map(|sides| size_of_val(&**sides));
        sides.unwrap_or(0) as u64
    }

    /// The leg of a swap on a stable curve prices the swap again, on the
    /// accounts the caller holds, for the turns its compute is declared
    /// at; where it does not price, at the most turns there are.
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let (gives, receives) = if req.input == self.a.mint && req.output == self.b.mint {
            (&self.a, &self.b)
        } else if req.input == self.b.mint && req.output == self.a.mint {
            (&self.b, &self.a)
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape(
                "the program has no swap that pins its output",
            ));
        }
        // A swap with no quote has no leg: on a pool that is disabled, not
        // open yet, or whose cached price has expired.
        self.swaps_at(clock)?;
        // The only addresses a leg derives: the wallets' two token
        // accounts.
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &TOKEN_PROGRAM, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &TOKEN_PROGRAM, &receives.mint).ok_or(no_address)?;
        let swap = trade::swap(
            &trade::Accounts {
                pool: self.key,
                trader: req.trader,
                source,
                destination,
                a: self.a.trade_side(),
                b: self.b.trade_side(),
                protocol_fee: gives.protocol_fee,
                token_program: TOKEN_PROGRAM,
            },
            req.amount_in,
            written_minimum(req.min_out()),
        );
        let turns = match self.state.curve {
            Curve::ConstantProduct => 0,
            Curve::Stable(_) => self
                .swap(&Query {
                    accounts,
                    clock,
                    input: req.input,
                    amount: req.amount_in,
                    mode: Mode::ExactIn,
                    walk: req.walk,
                })
                .map_or(2 * price::STABLE_TURNS, |swap| swap.turns),
        };
        let needs = |address: Address, owner: Address, mint: Address| TokenAccount {
            address,
            owner,
            mint,
            token_program: TOKEN_PROGRAM,
        };
        Ok(Leg {
            swap,
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![
                needs(source, req.trader, gives.mint),
                needs(destination, req.recipient, receives.mint),
            ],
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: self.compute_units(turns),
        })
    }
}
