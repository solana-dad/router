//! **A pool, opened**: what its account said when it was written, and the
//! token program of each mint. A quote reads the pool's two vaults, and
//! each mint under Token-2022 that can come to stop or to tax a transfer,
//! once for a state that stands ([`Pool::work_out`]); a leg reads nothing
//! and derives the wallets' two token accounts.

use std::sync::Arc;

use dad_token::address::{is_token_program, TOKEN_PROGRAM};
use dad_token::fee::TransferFeeConfig;
use dad_token::mint::MintOf;
use dad_token::{account as token_account, mint as token_mint, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{Curve, PoolState};
use crate::price::{self, Swapped};
use crate::program::{self, PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a swap is declared at**, by the owner's fee: a model of what
/// its instruction burns, measured on the venue's program on every
/// recorded case, both ways, from an atom to the most a vault takes.
///
/// Most of a swap is the pool tokens the owner's fee is worth, which the
/// program works out with a square root at every swap that charges one:
/// the larger the fee against the reserve, the more it burns. A swap of a
/// pool whose owner takes under a tenth burnt 48,015 to 77,145 units (all
/// of the token program, then Token-2022 sides and a transfer fee), and
/// is declared at 100,000: a fifth over the most, and room for the
/// creation of a token account beside it. One whose owner takes 99% burnt
/// 64,133 to 107,400, and is declared at 140,000.
const SWAP_COMPUTE_UNITS: u32 = 100_000;
const LARGE_OWNER_FEE_COMPUTE_UNITS: u32 = 140_000;

const NOT_PRICED: &str = "a curve of the pool this module does not price";
const NO_FEES_LEFT: Refusal = Refusal::Degenerate(
    "the pool's fees are the whole of a swap, or a fraction the program refuses",
);

/// **The reserves a swap is priced on**: the two vaults' balances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserves {
    pub a: u64,
    pub b: u64,
}

/// What a quote withholds of each side's mint, A's first, each as it is
/// refused.
type MintFees = [Result<Option<TransferFeeConfig>, Refusal>; 2];

/// The reserve in and out of a query, and what the input's and the
/// output's mints withhold.
type Sides = (
    u64,
    u64,
    Option<TransferFeeConfig>,
    Option<TransferFeeConfig>,
);

/// **What a pool's quotes read**, each as it is refused.
#[derive(Debug, Clone)]
struct Read {
    reserves: Result<Reserves, Refusal>,
    fees: MintFees,
}

/// **A swap of a query, priced whole**: what leaves the trader, what
/// reaches the recipient, and the program's own numbers between.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priced {
    /// What the program takes from the trader's source: what the curve
    /// keeps and the two fees, and what the input's mint withholds on
    /// that. At most the amount asked; the rest stays with the trader.
    pub takes: u64,
    /// What reaches the recipient: what the vault sends, less what the
    /// output's mint withholds.
    pub receives: u64,
    /// The program's swap, on what reached the vault.
    pub swapped: Swapped,
}

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// The authority of its vaults, derived once from the pool's address and
/// bump, and the token program of each mint: a pool opened again
/// ([`Pool::reopen`]) carries them over while the account states the same
/// bump and the same mints, and derives nothing.
#[derive(Debug, Clone)]
pub struct FluxBeamPool {
    key: Address,
    state: PoolState,
    authority: Address,
    a: Side,
    b: Side,
    /// Whether a quote reads the mint of each side: one under Token-2022
    /// that can come to stop or to tax a transfer.
    watched: [bool; 2],
    worked: Worked<Read>,
}

impl FluxBeamPool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account and its two mints. What [`dad_venue::Venue::open`] opens,
    /// as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<FluxBeamPool, Refusal> {
        FluxBeamPool::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&FluxBeamPool>,
    ) -> Result<FluxBeamPool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if state.mint_a == state.mint_b {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        if !is_token_program(&state.pool_token_program) {
            return Err(Refusal::Degenerate(
                "the pool mint's program is not a token program",
            ));
        }
        let kept = kept.filter(|kept| {
            kept.state.bump == state.bump
                && kept.state.mint_a == state.mint_a
                && kept.state.mint_b == state.mint_b
        });
        let authority = match kept {
            Some(kept) => kept.authority,
            None => program::authority(&key, state.bump).ok_or(Refusal::Degenerate(
                "the pool's bump gives its vaults no authority",
            ))?,
        };
        let mut watched = [false; 2];
        let mut sides = [state.mint_a, state.mint_b].map(|mint| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            // Both sides are token accounts: SOL is traded wrapped.
            native: false,
        });
        for (i, side) in sides.iter_mut().enumerate() {
            let mint = accounts.account(&side.mint)?;
            if !is_token_program(&mint.owner) {
                return Err(Refusal::Degenerate(
                    "a mint of the pool is not a token program's",
                ));
            }
            side.token_program = mint.owner;
            watched[i] = token_mint::watched(&mint)?;
        }
        let [a, b] = sides;
        Ok(FluxBeamPool {
            key,
            state,
            authority,
            a,
            b,
            watched,
            worked: Worked::NONE,
        })
    }

    /// **The reserves a swap is priced on now**, from the pool's two
    /// vaults as the caller holds them.
    pub fn tracked_reserves(&self, accounts: &dyn Accounts) -> Result<Reserves, Refusal> {
        Ok(Reserves {
            a: self.vault(accounts, &self.state.vault_a, &self.a)?,
            b: self.vault(accounts, &self.state.vault_b, &self.b)?,
        })
    }

    /// The balance of a vault of the pool: an account of its side's token
    /// program and mint, held by the pool's authority, not frozen.
    fn vault(&self, accounts: &dyn Accounts, vault: &Address, side: &Side) -> Result<u64, Refusal> {
        let account = accounts.owned(vault, &side.token_program)?;
        let account = token_account::decode(&account.data, &side.token_program).ok_or(
            Refusal::Degenerate("a vault of the pool is not a token account"),
        )?;
        if account.mint != side.mint {
            return Err(Refusal::Degenerate(
                "a vault of the pool is of another mint",
            ));
        }
        if account.owner != self.authority {
            return Err(Refusal::Degenerate(
                "a vault of the pool is not its authority's",
            ));
        }
        if account.frozen {
            return Err(Refusal::Inactive("a vault of the pool is frozen"));
        }
        Ok(account.amount)
    }

    /// What the mint of `side` withholds on a transfer now, where it is
    /// one a quote reads. A mint its issuer has paused does not trade, and
    /// one that calls a program on transfer, or does not transfer, is not
    /// priced.
    fn transfer_fee(
        accounts: &dyn Accounts,
        side: &Side,
        read: bool,
    ) -> Result<Option<TransferFeeConfig>, Refusal> {
        if !read {
            return Ok(None);
        }
        let mint = accounts.owned(&side.mint, &side.token_program)?;
        token_mint::movable_fee(&mint.data, MintOf::Pool)
    }

    fn read(&self, accounts: &dyn Accounts) -> Read {
        Read {
            reserves: self.tracked_reserves(accounts),
            fees: [
                Self::transfer_fee(accounts, &self.a, self.watched[0]),
                Self::transfer_fee(accounts, &self.b, self.watched[1]),
            ],
        }
    }

    /// `true` for a swap that gives mint A.
    fn a_in(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.a.mint {
            Ok(true)
        } else if *input == self.b.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// What a quote and a spot answer read first, in the contract's
    /// order: zero, the mint, the curve, the fees, then the reserves in
    /// and out and what each mint withholds.
    fn sides(&self, q: &Query<'_>) -> Result<Sides, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let a_in = self.a_in(&q.input)?;
        if Curve::of(self.state.curve) != Curve::ConstantProduct {
            return Err(Refusal::Unsupported(NOT_PRICED));
        }
        if price::left(&self.state.fees).is_none() {
            return Err(NO_FEES_LEFT);
        }
        let fresh;
        let read = match self.worked.at(q.accounts) {
            Some(read) => read,
            None => {
                fresh = self.read(q.accounts);
                &fresh
            }
        };
        let reserves = read.reserves.clone()?;
        let fee_a = read.fees[0].clone()?;
        let fee_b = read.fees[1].clone()?;
        Ok(if a_in {
            (reserves.a, reserves.b, fee_a, fee_b)
        } else {
            (reserves.b, reserves.a, fee_b, fee_a)
        })
    }

    /// **The swap of an exact-in query, priced whole** ([`Priced`]), as
    /// the program prices it: what arrives of the amount after the input
    /// mint's fee is swapped, the program takes back what the curve keeps
    /// and the fees, grossed up by the input mint's fee, and the recipient
    /// receives what the vault sends less the output mint's.
    pub fn priced(&self, q: &Query<'_>) -> Result<Priced, Refusal> {
        let (reserve_in, reserve_out, fee_in, fee_out) = self.sides(q)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let epoch = q.clock.epoch;
        let withheld = |fee: &Option<TransferFeeConfig>, amount: u64| match fee {
            Some(fee) => fee.fee(amount, epoch),
            None => Some(0),
        };
        let arrives = q
            .amount
            .saturating_sub(withheld(&fee_in, q.amount).ok_or(Refusal::NoDepth)?);
        // The vault takes what arrives: past the most a balance can be
        // there is no swap.
        if reserve_in.checked_add(arrives).is_none() {
            return Err(Refusal::NoDepth);
        }
        let swapped = price::swap(arrives, reserve_in, reserve_out, &self.state.fees)
            .ok_or(Refusal::NoDepth)?;
        let takes = match &fee_in {
            Some(fee) => {
                let gross = fee.active(epoch).pre_fee_amount(swapped.takes);
                let inverse = gross.and_then(|gross| fee.fee(gross, epoch));
                swapped
                    .takes
                    .saturating_add(inverse.ok_or(Refusal::NoDepth)?)
            }
            None => swapped.takes,
        };
        let receives = swapped
            .pays
            .saturating_sub(withheld(&fee_out, swapped.pays).ok_or(Refusal::NoDepth)?);
        if receives == 0 {
            return Err(Refusal::NoDepth);
        }
        Ok(Priced {
            takes,
            receives,
            swapped,
        })
    }

    /// What a swap on the pool is declared at: more where the owner
    /// takes a tenth of a swap or more.
    pub const fn compute_units(&self) -> u32 {
        let owner = self.state.fees.owner_trade;
        // `n / d ≥ 1 / 10`, multiplied out; a fraction over nothing
        // charges nothing.
        if owner.denominator != 0 && (owner.numerator as u128) * 10 >= owner.denominator as u128 {
            LARGE_OWNER_FEE_COMPUTE_UNITS
        } else {
            SWAP_COMPUTE_UNITS
        }
    }
}

impl Pool for FluxBeamPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// Mint A is the base, as the pool's account orders them.
    fn pair(&self) -> Pair {
        Pair {
            base: self.a,
            quote: self.b,
        }
    }

    /// The pool's two vaults, then each mint a quote reads, the input's
    /// first.
    fn reads(&self, input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = Vec::with_capacity(4);
        keys.extend([self.state.vault_a, self.state.vault_b]);
        let mints = if *input == self.b.mint {
            [(&self.b, self.watched[1]), (&self.a, self.watched[0])]
        } else {
            [(&self.a, self.watched[0]), (&self.b, self.watched[1])]
        };
        keys.extend(
            mints
                .into_iter()
                .filter(|(_, watched)| *watched)
                .map(|(side, _)| side.mint),
        );
        keys
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let priced = self.priced(q)?;
        Ok(Quoted {
            amount: priced.receives,
            fee_amount: priced
                .swapped
                .trade_fee
                .saturating_add(priced.swapped.owner_fee),
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    /// Refused as a quote is for the pool's state, never for the amount or
    /// the mode. A mint's transfer fee is its own at the amount each side
    /// really moves.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let (reserve_in, reserve_out, fee_in, fee_out) = self.sides(q)?;
        let epoch = q.clock.epoch;
        let left = |fee: &Option<TransferFeeConfig>, sent: u64| match fee {
            Some(fee) => fee.amount_after_fee(sent, epoch),
            None => Some(sent),
        };
        let sent_for = |fee: &Option<TransferFeeConfig>, left: u64| match fee {
            Some(fee) => fee.active(epoch).pre_fee_amount(left),
            None => Some(left),
        };
        // A mint that leaves nothing of the largest transfer there is
        // leaves nothing of any: nothing trades across it.
        let trades = |fee: &Option<TransferFeeConfig>| left(fee, u64::MAX) != Some(0);
        if !trades(&fee_in) || !trades(&fee_out) {
            return Err(Refusal::NoDepth);
        }
        let at_rate = |amount: u64, exact_in: bool| {
            price::at_spot(amount, reserve_in, reserve_out, &self.state.fees, exact_in)
                .ok_or(Refusal::NoDepth)
        };
        match q.mode {
            Mode::ExactIn => {
                let arrived = left(&fee_in, q.amount).ok_or(Refusal::NoDepth)?;
                let sent = at_rate(arrived, true)?;
                if sent == u64::MAX {
                    return Ok(sent);
                }
                left(&fee_out, sent).ok_or(Refusal::NoDepth)
            }
            Mode::ExactOut => {
                let sent = sent_for(&fee_out, q.amount);
                let takes = at_rate(sent.unwrap_or(q.amount), false)?;
                Ok(sent
                    .and_then(|_| sent_for(&fee_in, takes))
                    .unwrap_or(u64::MAX))
            }
        }
    }

    /// **The small-trade bound** ([`price::small_trade_bound`]): what the
    /// program's two fees, each rounded down, leave a swap over their
    /// fractions, at the rate, on what arrives of the amount. Nothing for
    /// an amount of the output: the program pins none. Nothing where there
    /// is no answer.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode == Mode::ExactOut || q.amount == 0 {
            return 0;
        }
        let Ok((reserve_in, reserve_out, fee_in, _)) = self.sides(q) else {
            return 0;
        };
        let arrived = match &fee_in {
            Some(fee) => fee.amount_after_fee(q.amount, q.clock.epoch),
            None => Some(q.amount),
        };
        arrived.map_or(0, |arrived| {
            price::small_trade_bound(arrived, reserve_in, reserve_out, &self.state.fees)
        })
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            FluxBeamPool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The two vaults, and what each mint a quote reads withholds.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let (gives, receives, vault_in, vault_out) =
            if req.input == self.a.mint && req.output == self.b.mint {
                (&self.a, &self.b, self.state.vault_a, self.state.vault_b)
            } else if req.input == self.b.mint && req.output == self.a.mint {
                (&self.b, &self.a, self.state.vault_b, self.state.vault_a)
            } else {
                return Err(Decline::Layout("the mints are not the pool's"));
            };
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if Curve::of(self.state.curve) != Curve::ConstantProduct {
            return Err(Decline::Layout(NOT_PRICED));
        }
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        let swap = trade::swap(
            &trade::Accounts {
                pool: self.key,
                authority: self.authority,
                trader: req.trader,
                source,
                destination,
                vault_in,
                vault_out,
                pool_mint: self.state.pool_mint,
                fee_account: self.state.fee_account,
                mint_in: gives.mint,
                mint_out: receives.mint,
                token_program_in: gives.token_program,
                token_program_out: receives.token_program,
                pool_token_program: self.state.pool_token_program,
            },
            req.amount_in,
            // The limit is the request's own: the program holds what
            // reaches the destination to it, after the output mint's fee.
            req.min_out(),
        );
        let needs = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        // Where the program would leave atoms of this input with the
        // trader (it takes back the least input that keeps its product),
        // a route that holds its source to the whole input is refused
        // (`ClaimAboveCap`): the leg names no place for its input, and
        // goes alone, as its own instruction, where the leftover is the
        // trader's.
        let whole = match self.priced(&Query {
            accounts,
            clock,
            input: req.input,
            amount: req.amount_in,
            mode: Mode::ExactIn,
            walk: req.walk,
        }) {
            Ok(priced) => priced.takes >= req.amount_in,
            Err(Refusal::NotHeld(key)) => return Err(Decline::NotHeld(key)),
            Err(Refusal::Absent(key)) => return Err(Decline::Absent(key)),
            Err(_) => true,
        };
        Ok(Leg {
            swap,
            amount_in_at: whole.then_some(trade::AMOUNT_IN_AT),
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
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: self.compute_units(),
        })
    }
}
