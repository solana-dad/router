//! **A pair, opened**: what its account said when it was written, ready to
//! be quoted and built on.

use std::sync::{Arc, Mutex};

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::fee::TransferFeeConfig;
use dad_token::mint::MintOf;
use dad_token::{mint as token_mint, pda, TransferFee};
use dad_venue::{
    Accounts, Address, Clock, Decline, Held, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted,
    Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{array_of, Bin, PairState, BINS_PER_ARRAY};
use crate::price::{self, Failed, Fees, Walked, MAX_BINS};
use crate::program::{self, PROGRAM};
use crate::trade;
use crate::INFO;

/// The bins a swap may come to on either side of the active one, and that
/// one: what a pair works out of its arrays.
const WINDOW: usize = 2 * MAX_BINS as usize + 1;

/// The addresses of arrays a pair keeps: the four around its active bin,
/// its own and its hook's.
const ARRAYS_KEPT: usize = 8;

const NOT_AN_ARRAY: Refusal = Refusal::Degenerate("not the pair's bin array");
const NO_ADDRESS: Refusal = Refusal::Degenerate("an account of the pair has no address");
const NO_ARRAYS: Refusal = Refusal::NoDepth;

/// A pair, opened.
#[derive(Debug, Clone)]
pub struct SarosDlmm {
    key: Address,
    state: PairState,
    x: Side,
    y: Side,
    /// The addresses of the arrays its swaps named, by their index, the
    /// pair's (`false`) and its hook's (`true`): each derived the first
    /// time, and shared by every state of the pair opened from the one
    /// before ([`Pool::reopen`]).
    arrays: Arc<Mutex<Vec<(bool, u32, Address)>>>,
    /// What its quotes read, where the caller's accounts stand.
    worked: Worked<Read>,
}

/// What a pair's quotes read, worked out once.
#[derive(Debug, Clone)]
struct Read {
    /// What the mint of X and the mint of Y withhold.
    fees: [Result<Option<TransferFeeConfig>, Refusal>; 2],
    /// The bins around the active one, or why there are none.
    window: Result<Window, Refusal>,
}

/// **The two arrays a swap names**: the index of the lower one and both
/// addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Chosen {
    lower: u32,
    keys: [Address; 2],
}

impl Chosen {
    /// `true` where bin `id` is in one of the two arrays.
    fn holds(&self, id: u32) -> bool {
        (id / BINS_PER_ARRAY).wrapping_sub(self.lower) < 2
    }
}

/// The bytes of the two arrays, the lower one's first.
type ArrayBytes = [Arc<[u8]>; 2];

/// The bins a swap may come to, as the two arrays hold them.
#[derive(Debug, Clone)]
struct Window {
    chosen: Chosen,
    /// Bin `active − 24 + i` at `i`, where the arrays hold it.
    bins: [Bin; WINDOW],
}

/// Where a walk reads its bins: the window worked out, or the two arrays.
enum Bins<'a> {
    Window(&'a Window),
    Arrays(Chosen, ArrayBytes),
}

impl SarosDlmm {
    /// **The pair at `key`, from what `accounts` hold of it**: its own
    /// account and its two mints' owners. What
    /// [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<SarosDlmm, Refusal> {
        SarosDlmm::open(key, accounts, None)
    }

    /// The same, keeping what was derived and read for the state `before`.
    pub(crate) fn open(
        key: Address,
        accounts: &dyn Accounts,
        before: Option<&SarosDlmm>,
    ) -> Result<SarosDlmm, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PairState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pair"))?;
        if state.mint_x == state.mint_y {
            return Err(Refusal::Degenerate("the pair's two mints are one"));
        }
        // The token program of each mint is its owner: the pair does not
        // state it. A pair opened again keeps what it read.
        let (x, y) = match before {
            Some(before) => (before.x, before.y),
            None => (side(state.mint_x, accounts)?, side(state.mint_y, accounts)?),
        };
        Ok(SarosDlmm {
            key,
            x,
            y,
            state,
            arrays: match before {
                Some(before) => Arc::clone(&before.arrays),
                None => Arc::new(Mutex::new(Vec::with_capacity(ARRAYS_KEPT))),
            },
            worked: Worked::NONE,
        })
    }

    /// The pair as its account had it.
    pub fn state(&self) -> &PairState {
        &self.state
    }

    /// The address of the array of index `index`, the pair's or its hook's
    /// (`hook`): the one kept, or derived now and kept.
    fn array_key(&self, hook: Option<&Address>, index: u32) -> Result<Address, Refusal> {
        let derive = || match hook {
            Some(hook) => program::hook_bin_array(hook, index),
            None => program::bin_array(&self.key, index),
        };
        let Ok(mut kept) = self.arrays.lock() else {
            return derive().ok_or(NO_ADDRESS);
        };
        let of_hook = hook.is_some();
        if let Some((_, _, key)) = kept.iter().find(|(h, i, _)| *h == of_hook && *i == index) {
            return Ok(*key);
        }
        let key = derive().ok_or(NO_ADDRESS)?;
        if kept.len() == ARRAYS_KEPT {
            kept.clear();
        }
        kept.push((of_hook, index, key));
        Ok(key)
    }

    /// **The lower arrays a swap may name, in the order they are tried**:
    /// the pair of arrays the active bin sits in the middle of (the one
    /// below it where the bin is in the lower half of its array), then,
    /// where one of those is not there, the other pair that holds the
    /// active bin.
    fn lowers(&self) -> [Option<u32>; 2] {
        let active = self.state.active_id;
        let own = active / BINS_PER_ARRAY;
        if active % BINS_PER_ARRAY < BINS_PER_ARRAY / 2 {
            match own.checked_sub(1) {
                Some(below) => [Some(below), Some(own)],
                None => [Some(own), None],
            }
        } else {
            [Some(own), own.checked_sub(1)]
        }
    }

    /// Whether the account at `key` is the pair's array of `index`: `None`
    /// where the chain does not have it.
    fn array_there(
        &self,
        key: &Address,
        index: u32,
        accounts: &dyn Accounts,
    ) -> Result<Option<Arc<[u8]>>, Refusal> {
        match accounts.get(key) {
            Held::NotHeld => Err(Refusal::NotHeld(*key)),
            Held::Absent => Ok(None),
            Held::Present(account) => {
                if account.owner != PROGRAM || array_of(&account.data) != Some((self.key, index)) {
                    return Err(NOT_AN_ARRAY);
                }
                Ok(Some(account.data))
            }
        }
    }

    /// **The two arrays a swap names, and their bytes**: the first pair of
    /// [`SarosDlmm::lowers`] the chain has both of.
    fn chosen(&self, accounts: &dyn Accounts) -> Result<(Chosen, ArrayBytes), Refusal> {
        for lower in self.lowers().into_iter().flatten() {
            let upper = lower.checked_add(1).ok_or(NO_ADDRESS)?;
            let keys = [self.array_key(None, lower)?, self.array_key(None, upper)?];
            let (Some(low), Some(high)) = (
                self.array_there(&keys[0], lower, accounts)?,
                self.array_there(&keys[1], upper, accounts)?,
            ) else {
                continue;
            };
            return Ok((Chosen { lower, keys }, [low, high]));
        }
        Err(NO_ARRAYS)
    }

    /// The bins around the active one, worked out.
    fn window(&self, accounts: &dyn Accounts) -> Result<Window, Refusal> {
        let (chosen, data) = self.chosen(accounts)?;
        let mut bins = [Bin::default(); WINDOW];
        let first = i64::from(self.state.active_id) - i64::from(MAX_BINS);
        for (i, bin) in bins.iter_mut().enumerate() {
            let Ok(id) = u32::try_from(first + i as i64) else {
                continue;
            };
            if let Some(held) = read_bin(&chosen, &data, id) {
                *bin = held;
            }
        }
        Ok(Window { chosen, bins })
    }

    /// `true` where `input` is token X: the price falls.
    fn swap_for_y(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.x.mint {
            Ok(true)
        } else if *input == self.y.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// The side a swap gives, and the one it receives.
    fn sides(&self, swap_for_y: bool) -> (&Side, &Side) {
        if swap_for_y {
            (&self.x, &self.y)
        } else {
            (&self.y, &self.x)
        }
    }

    /// What the mint of `side` withholds on a transfer. A mint that calls a
    /// program on transfer, or does not transfer, is not priced.
    fn withheld(
        side: &Side,
        accounts: &dyn Accounts,
    ) -> Result<Option<TransferFeeConfig>, Refusal> {
        if side.token_program == TOKEN_PROGRAM {
            return Ok(None);
        }
        let mint = accounts.owned(&side.mint, &side.token_program)?;
        token_mint::movable_fee(&mint.data, MintOf::Pair)
    }

    /// The fee of the mint of X (`x`) or of Y at `epoch`, worked out or
    /// read.
    fn fee_of(
        &self,
        read: Option<&Read>,
        x: bool,
        q: &Query<'_>,
    ) -> Result<Option<TransferFee>, Refusal> {
        let config = match read {
            Some(read) => {
                let [of_x, of_y] = &read.fees;
                if x { of_x } else { of_y }.clone()?
            }
            None => Self::withheld(if x { &self.x } else { &self.y }, q.accounts)?,
        };
        Ok(config.map(|config| *config.active(q.clock.epoch)))
    }

    /// **What a quote and a spot answer read first**, in the contract's
    /// order: zero, the mint, the mints' fees, the fee references at the
    /// clock, the arrays.
    fn start<'a>(&'a self, q: &Query<'_>) -> Result<Start<'a>, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let swap_for_y = self.swap_for_y(&q.input)?;
        let read = self.worked.at(q.accounts);
        let fee_in = self.fee_of(read, swap_for_y, q)?;
        let fee_out = self.fee_of(read, !swap_for_y, q)?;
        let fees = Fees::at(
            &self.state.fee,
            self.state.bin_step,
            self.state.active_id,
            q.clock.unix_timestamp,
        )
        .ok_or(Refusal::Degenerate(
            "the program cannot work out the pair's fee at the clock",
        ))?;
        let bins = match read {
            Some(read) => Bins::Window(read.window.as_ref().map_err(Clone::clone)?),
            None => {
                let (chosen, data) = self.chosen(q.accounts)?;
                Bins::Arrays(chosen, data)
            }
        };
        Ok(Start {
            swap_for_y,
            fee_in,
            fee_out,
            fees,
            bins,
        })
    }

    /// The bin `id` as the walk reads it: `None` outside the two arrays.
    fn bin(&self, bins: &Bins<'_>, id: u32) -> Option<Bin> {
        match bins {
            Bins::Window(window) => {
                if !window.chosen.holds(id) {
                    return None;
                }
                let first = i64::from(self.state.active_id) - i64::from(MAX_BINS);
                let at = usize::try_from(i64::from(id) - first).ok()?;
                window.bins.get(at).copied()
            }
            Bins::Arrays(chosen, data) => read_bin(chosen, data, id),
        }
    }

    /// The walk of `amount`, as the program walks it.
    fn walk(&self, start: &Start<'_>, amount: u64, exact_in: bool) -> Result<Walked, Refusal> {
        price::walk(
            &start.fees,
            self.state.bin_step,
            self.state.active_id,
            amount,
            start.swap_for_y,
            exact_in,
            |id| self.bin(&start.bins, id),
        )
        .map_err(|failed| match failed {
            Failed::OutOfArrays | Failed::TooManyBins => Refusal::NoDepth,
            Failed::Arithmetic => Refusal::NoDepth,
        })
    }
}

/// What a quote starts from.
struct Start<'a> {
    swap_for_y: bool,
    fee_in: Option<TransferFee>,
    fee_out: Option<TransferFee>,
    fees: Fees,
    bins: Bins<'a>,
}

/// Bin `id` of the two arrays `data` of `chosen`, `None` outside them.
fn read_bin(chosen: &Chosen, data: &ArrayBytes, id: u32) -> Option<Bin> {
    if !chosen.holds(id) {
        return None;
    }
    let which = usize::try_from((id / BINS_PER_ARRAY).wrapping_sub(chosen.lower)).ok()?;
    Bin::read(data.get(which)?, id % BINS_PER_ARRAY)
}

/// The side of `mint`: its owner is its token program.
fn side(mint: Address, accounts: &dyn Accounts) -> Result<Side, Refusal> {
    let account = accounts.account(&mint)?;
    if account.owner != TOKEN_PROGRAM && account.owner != TOKEN_2022_PROGRAM {
        return Err(Refusal::Degenerate(
            "a mint of the pair is no token program's",
        ));
    }
    Ok(Side {
        mint,
        token_program: account.owner,
        // Both sides are token accounts: SOL is traded wrapped.
        native: false,
    })
}

impl Pool for SarosDlmm {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: self.x,
            quote: self.y,
        }
    }

    /// The two arrays around the active bin, and the other pair's where
    /// one of those is not there; a Token-2022 mint, for its fee.
    fn reads(&self, _input: &Address, _walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = Vec::with_capacity(5);
        for (n, lower) in self.lowers().into_iter().flatten().enumerate() {
            let upper = lower.saturating_add(1);
            let pair = [self.array_key(None, lower), self.array_key(None, upper)];
            let mut both = n == 0;
            for (index, key) in [lower, upper].into_iter().zip(pair) {
                let Ok(key) = key else { continue };
                if !keys.contains(&key) {
                    keys.push(key);
                }
                both &= matches!(self.array_there(&key, index, accounts), Ok(Some(_)));
            }
            if both {
                break;
            }
        }
        for side in [&self.x, &self.y] {
            if side.token_program != TOKEN_PROGRAM {
                keys.push(side.mint);
            }
        }
        keys
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let start = self.start(q)?;
        let (amount, walked) = match q.mode {
            Mode::ExactIn => {
                let net =
                    price::arrives(start.fee_in.as_ref(), q.amount).ok_or(Refusal::NoDepth)?;
                if net == 0 {
                    return Err(Refusal::NoDepth);
                }
                let walked = self.walk(&start, net, true)?;
                let got = price::arrives(start.fee_out.as_ref(), walked.amount)
                    .ok_or(Refusal::NoDepth)?;
                (got, walked)
            }
            Mode::ExactOut => {
                let need =
                    price::sent_for(start.fee_out.as_ref(), q.amount).ok_or(Refusal::NoDepth)?;
                let walked = self.walk(&start, need, false)?;
                let gives = price::sent_for(start.fee_in.as_ref(), walked.amount)
                    .ok_or(Refusal::NoDepth)?;
                (gives, walked)
            }
        };
        if amount == 0 {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount,
            fee_amount: walked.fee,
            fee_mint: q.input,
            walk_steps: Some(walked.bins as u16),
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let start = self.start(q)?;
        let (price, rate) = price::first(
            &start.fees,
            self.state.bin_step,
            self.state.active_id,
            start.swap_for_y,
            |id| self.bin(&start.bins, id),
        )
        .ok_or(Refusal::NoDepth)?;
        price::at_spot(
            q.amount,
            price,
            rate,
            start.swap_for_y,
            q.mode == Mode::ExactIn,
            start.fee_in.as_ref(),
            start.fee_out.as_ref(),
        )
        .ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            SarosDlmm::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// What each mint withholds, and the bins a swap may come to.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| Read {
            fees: [&self.x, &self.y].map(|side| Self::withheld(side, accounts)),
            window: self.window(accounts),
        });
    }

    /// The bins worked out.
    fn prepared_bytes(&self) -> u64 {
        self.worked.value().map_or(0, |read| {
            read.window
                .as_ref()
                .map_or(0, |w| size_of_val(&w.bins) as u64)
        })
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let swap_for_y = if req.input == self.x.mint && req.output == self.y.mint {
            true
        } else if req.input == self.y.mint && req.output == self.x.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        let (chosen, _) = self.chosen(accounts)?;
        let (input, output) = self.sides(swap_for_y);
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &input.token_program, &input.mint).ok_or(no_address.clone())?;
        let destination = pda::ata(&req.recipient, &output.token_program, &output.mint)
            .ok_or(no_address.clone())?;
        let vault = |side: &Side| pda::ata(&self.key, &side.token_program, &side.mint);
        let (vault_x, vault_y) = (
            vault(&self.x).ok_or(no_address.clone())?,
            vault(&self.y).ok_or(no_address.clone())?,
        );
        let (user_x, user_y) = if swap_for_y {
            (source, destination)
        } else {
            (destination, source)
        };
        let hook_arrays = match &self.state.hook {
            Some(hook) => Some([
                self.array_key(Some(hook), chosen.lower)?,
                self.array_key(Some(hook), chosen.lower.checked_add(1).ok_or(no_address)?)?,
            ]),
            None => None,
        };
        let (amount, limit, exact_in) = match req.mode {
            Mode::ExactIn => (req.amount_in, req.min_out(), true),
            Mode::ExactOut => (req.amount_out, req.max_in(), false),
        };
        let swap = trade::swap(
            &trade::Accounts {
                pair: self.key,
                mint_x: self.x.mint,
                mint_y: self.y.mint,
                arrays: chosen.keys,
                vault_x,
                vault_y,
                user_x,
                user_y,
                trader: req.trader,
                token_program_x: self.x.token_program,
                token_program_y: self.y.token_program,
                hook: self.state.hook,
                hook_arrays,
            },
            &trade::Args {
                amount,
                limit,
                swap_for_y,
                exact_in,
            },
        );
        let needs = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        let sides_2022 = [input, output]
            .iter()
            .filter(|side| side.token_program != TOKEN_PROGRAM)
            .count() as u32;
        Ok(Leg {
            swap,
            amount_in_at: match req.mode {
                Mode::ExactIn => Some(trade::AMOUNT_AT),
                Mode::ExactOut => None,
            },
            amount_in_mask: None,
            source,
            destination,
            input_token_program: input.token_program,
            output_token_program: output.token_program,
            before: Vec::new(),
            token_accounts: vec![
                needs(source, req.trader, input),
                needs(destination, req.recipient, output),
            ],
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: crate::compute::units(
                req.walk_steps,
                self.state.hook.is_some(),
                sides_2022,
            ),
        })
    }
}
