//! **KitCurve: a launch curve** at an address derived from its coin,
//! priced on the virtual reserves its own account holds, that completes
//! when a buy takes its last token.
//!
//! The curve sells its coin for native SOL: a buy takes the trader's own
//! lamports, a sale pays them, and wrapped SOL is the name that side has
//! in a route. The account names neither mint: it is found from its coin
//! ([`curve_of`], `Venue::derive`), and `Venue::names` has nothing to say
//! of it. A complete curve has no quote and no leg; the pool it moves to
//! is the coin's pool of [`crate::KitVaults`] against wrapped SOL, at an
//! address derived from the same coin ([`successor_of`]).
//!
//! What the made-up program does:
//!
//! - a buy pays `⌊vb · n / (vq + n)⌋` of the coin for `n`, what is left of
//!   the input once the fee, `⌈in · bps / 10⁴⌉`, is taken; a buy past the
//!   curve's last real token is refused, and the buy that takes the last
//!   one completes it. A buy pins its output: it takes the least input
//!   whose net is `⌈vq · out / (vb − out)⌉`;
//! - a sale pays `g − ⌈g · bps / 10⁴⌉` of `g = ⌊vq · in / (vb + in)⌋`, out
//!   of the SOL the curve took (`real_quote`); it does not pin its output,
//!   and pays only the signer's own lamports;
//! - the spot rate is `vb · (10⁴ − bps) / (vq · 10⁴)` of the coin for an
//!   atom of SOL, and `vq · (10⁴ − bps) / (vb · 10⁴)` of SOL for an atom of
//!   the coin; a curve with no SOL to pay has no rate for a sale, and one
//!   with no coin left none for a buy.

use std::sync::Arc;

use dad_token::address::{SYSTEM_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda;
use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Account, AccountMeta, Accounts, Address, After, Candidate, Clock, Decline, Direction,
    FloorRule, Image, Info, Instruction, Inverse, Kind, Leg, LegReq, Mode, Named, Pair, PinsOutput,
    Pool, Query, Quoted, Refusal, Role, Row, Scan, Side, SignerBound, TokenAccount, Venue, Walk,
    Watch,
};

use crate::accounts::{self, address, Chain, Mint, LAMPORTS};
use crate::math::{self, BPS};
use crate::wrong::{self, Wrong};

/// The curve's program.
pub const PROGRAM: Address = address("kit curve program");
/// The length of a curve's account.
pub const LEN: usize = 43;
const TAG: [u8; 8] = *b"kitcurve";

/// The instructions, by their first byte: each then takes an amount and a
/// limit, eight bytes each.
const BUY_EXACT_IN: u8 = 0;
const BUY_EXACT_OUT: u8 = 1;
const SELL_EXACT_IN: u8 = 2;
const DATA_LEN: u16 = 17;
const AMOUNT_AT: u16 = 1;
const LIMIT_AT: u16 = 9;
/// What a leg is declared at.
const COMPUTE_UNITS: u32 = 40_000;

const COMPLETE: Refusal = Refusal::Inactive("the curve is complete");

static WATCH: [Watch; 1] = [Watch {
    owner: PROGRAM,
    role: Role::Pool,
    prefix: &TAG,
    len: Some(LEN),
}];

static INFO: Info = Info {
    id: crate::CURVE_ID,
    name: "KitCurve",
    label: "Kit Curve",
    aliases: &["kit-curve"],
    program: PROGRAM,
    image: Image::Upgradeable(120_000),
    also_loads: &[],
    kind: Kind::Curve,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: false,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &WATCH,
    proved: &[],
    words: dad_venue::Words::OF_ITS_KIND,
};

const fn rule(op: u8) -> FloorRule {
    FloorRule {
        disc_len: 1,
        disc: [op, 0, 0, 0, 0, 0, 0, 0],
        data_len: DATA_LEN,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: LIMIT_AT,
    }
}

/// The two instructions whose limit is a real minimum: the exact-in buy
/// and the sale.
static RULES: [FloorRule; 2] = [rule(BUY_EXACT_IN), rule(SELL_EXACT_IN)];

/// The module, honest or with one wrong ([`KitCurve::twin`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KitCurve {
    wrong: Option<Wrong>,
}

/// The honest module: what a registry is handed.
pub static KIT_CURVE: KitCurve = KitCurve::HONEST;

impl KitCurve {
    pub const HONEST: KitCurve = KitCurve { wrong: None };

    /// The wrongs the contract's checks catch on a curve. Not the ones of
    /// a pair or its vaults, nor a scan: the account names no mint, and
    /// every curve is derived.
    pub const TWINS: [Wrong; 7] = [
        Wrong::PinsElsewhere,
        Wrong::QuotesElsewhere,
        Wrong::PaysTheTrader,
        Wrong::NoTrading,
        Wrong::SaysStopped,
        Wrong::FeeLeftOut,
        Wrong::SpotByDepth,
    ];

    /// The module with one wrong answer, and every other its own.
    pub const fn twin(wrong: Wrong) -> KitCurve {
        KitCurve { wrong: Some(wrong) }
    }

    pub const fn wrong(&self) -> Option<Wrong> {
        self.wrong
    }
}

/// **The curve of `coin`**: the program's address for `curve` and the
/// coin.
pub fn curve_of(coin: &Address) -> Option<Address> {
    pda::find(&[b"curve", coin.as_ref()], &PROGRAM).map(|(key, _)| key)
}

/// **The pool a complete curve of `coin` moves to**: the coin's pool of
/// [`crate::KitVaults`] against wrapped SOL, which
/// [`crate::KitVaults`]'s `derive` gives from the coin.
pub fn successor_of(coin: &Address) -> Option<Address> {
    crate::vaults::canonical(coin, &WRAPPED_SOL_MINT)
}

/// **A curve's account**, field by field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveState {
    /// The coin's reserve the price is taken on.
    pub virtual_base: u64,
    /// The SOL reserve the price is taken on.
    pub virtual_quote: u64,
    /// The coin the curve has left to sell.
    pub real_base: u64,
    /// The SOL the curve took, out of which it pays a sale.
    pub real_quote: u64,
    pub fee_bps: u16,
    pub complete: bool,
}

/// A swap on a curve: what it pays or takes, its fee in SOL, and the curve
/// it leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swapped {
    pub amount: u64,
    pub fee: u64,
    pub after: CurveState,
}

impl CurveState {
    /// A curve as it opens: a thousand million million atoms of its coin
    /// against 25 SOL, of which it sells four in five, at 1%.
    pub const LAUNCH: CurveState = CurveState {
        virtual_base: 1_000_000_000_000_000,
        virtual_quote: 25_000_000_000,
        real_base: 800_000_000_000_000,
        real_quote: 0,
        fee_bps: 100,
        complete: false,
    };

    /// The bytes of its account.
    pub fn bytes(&self) -> Vec<u8> {
        let mut d = Vec::with_capacity(LEN);
        d.extend_from_slice(&TAG);
        for field in [
            self.virtual_base,
            self.virtual_quote,
            self.real_base,
            self.real_quote,
        ] {
            d.extend_from_slice(&field.to_le_bytes());
        }
        d.extend_from_slice(&self.fee_bps.to_le_bytes());
        d.push(u8::from(self.complete));
        d
    }

    /// The curve of an account's bytes; `None` for bytes that are not a
    /// curve's.
    pub fn decode(d: &[u8]) -> Option<CurveState> {
        if d.len() != LEN || d.get(..8) != Some(&TAG[..]) {
            return None;
        }
        let word = |at: usize| Some(u64::from_le_bytes(d.get(at..at + 8)?.try_into().ok()?));
        Some(CurveState {
            virtual_base: word(8)?,
            virtual_quote: word(16)?,
            real_base: word(24)?,
            real_quote: word(32)?,
            fee_bps: u16::from_le_bytes(d.get(40..42)?.try_into().ok()?),
            complete: match d.get(42)? {
                0 => false,
                1 => true,
                _ => return None,
            },
        })
    }

    /// A state the program prices: a fee under the whole, reserves to
    /// divide by.
    fn priced(self) -> Result<CurveState, Refusal> {
        if self.fee_bps >= BPS as u16 || self.virtual_base == 0 || self.virtual_quote == 0 {
            return Err(Refusal::Degenerate(
                "the curve's reserves or fee do not price",
            ));
        }
        Ok(self)
    }

    /// **A swap of `amount` on the curve**, the way `direction` says, and
    /// the curve it leaves. A sale with its output pinned is no swap of the
    /// program's, and a state it does not price (a fee of the whole or
    /// more, a reserve of nothing) is `degenerate`, as `open` answers it.
    pub fn swap(&self, direction: Direction, amount: u64, mode: Mode) -> Result<Swapped, Refusal> {
        if amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        // A state `open` refuses is refused here too: a fee of the whole
        // or more, or a reserve of nothing, prices no swap.
        self.priced()?;
        if direction == Direction::Sell && mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("a sale's output is not pinned"));
        }
        if self.complete {
            return Err(COMPLETE);
        }
        let (vb, vq) = (self.virtual_base, self.virtual_quote);
        let deeper = |x: u64, y: u64| x.checked_add(y).ok_or(Refusal::NoDepth);
        match (direction, mode) {
            (Direction::Buy, Mode::ExactIn) => {
                let fee = math::fee(amount, self.fee_bps);
                let net = amount - fee;
                let out = math::ratio(vb, net, deeper(vq, net)?).ok_or(Refusal::NoDepth)?;
                if net == 0 || out == 0 || out > self.real_base {
                    return Err(Refusal::NoDepth);
                }
                Ok(Swapped {
                    amount: out,
                    fee,
                    after: self.bought(out, net)?,
                })
            }
            (Direction::Buy, _) => {
                if amount > self.real_base || amount >= vb {
                    return Err(Refusal::NoDepth);
                }
                let net = math::ratio_up(vq, amount, vb - amount).ok_or(Refusal::NoDepth)?;
                let paid = math::gross_for(net, self.fee_bps).ok_or(Refusal::NoDepth)?;
                Ok(Swapped {
                    amount: paid,
                    fee: paid - net,
                    after: self.bought(amount, net)?,
                })
            }
            (Direction::Sell, _) => {
                let gross = math::ratio(vq, amount, deeper(vb, amount)?).ok_or(Refusal::NoDepth)?;
                let fee = math::fee(gross, self.fee_bps);
                if gross - fee == 0 || gross > self.real_quote {
                    return Err(Refusal::NoDepth);
                }
                Ok(Swapped {
                    amount: gross - fee,
                    fee,
                    after: CurveState {
                        virtual_base: deeper(vb, amount)?,
                        virtual_quote: vq - gross,
                        real_base: deeper(self.real_base, amount)?,
                        real_quote: self.real_quote - gross,
                        ..*self
                    },
                })
            }
        }
    }

    /// The curve a buy of `out` of the coin leaves, `net` of SOL entering
    /// it: complete where it sold its last token.
    fn bought(&self, out: u64, net: u64) -> Result<CurveState, Refusal> {
        let more = |x: u64| x.checked_add(net).ok_or(Refusal::NoDepth);
        let real_base = self.real_base - out;
        Ok(CurveState {
            virtual_base: self.virtual_base - out,
            virtual_quote: more(self.virtual_quote)?,
            real_base,
            real_quote: more(self.real_quote)?,
            complete: real_base == 0,
            ..*self
        })
    }

    /// **What `amount` is worth at the curve's spot rate**, the fee taken
    /// at `fee_bps`.
    fn at_spot(
        &self,
        direction: Direction,
        amount: u64,
        mode: Mode,
        fee_bps: u16,
    ) -> Result<u64, Refusal> {
        if self.complete {
            return Err(COMPLETE);
        }
        let nothing = match direction {
            Direction::Buy => self.real_base == 0,
            Direction::Sell => self.real_quote == 0,
        };
        if nothing {
            return Err(Refusal::NoDepth);
        }
        let kept = u128::from(BPS - u64::from(fee_bps));
        let whole = u128::from(BPS);
        let (vb, vq) = (
            u128::from(self.virtual_base),
            u128::from(self.virtual_quote),
        );
        Ok(match (direction, mode) {
            (Direction::Buy, Mode::ExactIn) => math::up(amount, vb * kept, vq * whole),
            (Direction::Buy, Mode::ExactOut) => math::down(amount, vq * whole, vb * kept),
            (Direction::Sell, Mode::ExactIn) => math::up(amount, vq * kept, vb * whole),
            (Direction::Sell, Mode::ExactOut) => math::down(amount, vb * whole, vq * kept),
        })
    }
}

/// **A curve to put on a made-up chain**: its coin and its account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveSpec {
    pub coin: Address,
    pub state: CurveState,
}

impl CurveSpec {
    /// The curve of `coin` as it opens ([`CurveState::LAUNCH`]).
    pub const fn new(coin: Address) -> CurveSpec {
        CurveSpec {
            coin,
            state: CurveState::LAUNCH,
        }
    }

    /// The curve's address ([`curve_of`]).
    ///
    /// # Panics
    ///
    /// Where no address is derived from the coin: one coin in 2²⁵⁵.
    pub fn key(&self) -> Address {
        curve_of(&self.coin).expect("a curve's address is derived from its coin")
    }

    /// What a curve is opened from: its address and its coin.
    pub fn candidate(&self) -> Candidate {
        Candidate::of_mint(self.key(), self.coin)
    }

    /// Its account, holding the SOL it took.
    pub fn account(&self) -> Account {
        accounts::account(
            PROGRAM,
            self.state.bytes(),
            LAMPORTS.saturating_add(self.state.real_quote),
        )
    }

    /// Puts the curve on `chain`, and its coin, a mint of the token
    /// program, where the chain says nothing of it. Its address.
    pub fn put(&self, chain: &mut Chain) -> Address {
        let key = self.key();
        chain
            .put(key, self.account())
            .put_if_unknown(self.coin, Mint::spl(6).account());
        key
    }
}

impl Venue for KitCurve {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// A buy, exact in or exact out, and a sale: the first byte of its
    /// data.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&[BUY_EXACT_IN], &[BUY_EXACT_OUT], &[SELL_EXACT_IN]]
    }

    /// The curve of `mint`, as its coin.
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        curve_of(mint)
            .map(|key| Candidate::of_mint(key, *mint))
            .into_iter()
            .collect()
    }

    /// No pair: the account names neither mint.
    fn names(&self, _role: Role, _data: &[u8]) -> Option<Named> {
        wrong::names(self.wrong, None)
    }

    /// A curve trades until it is complete.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        let state = CurveState::decode(data).filter(|_| role == Role::Pool);
        wrong::trading(self.wrong, state.map(|state| !state.complete))
    }

    /// None: every curve is derived.
    fn scan(&self, _mint: &Address) -> Vec<Scan> {
        wrong::scan(self.wrong, Vec::new())
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let account = accounts.owned(&at.pool, &PROGRAM)?;
        let state = CurveState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a curve"))?
            .priced()?;
        let coin = at.mint.ok_or(Refusal::Unsupported(
            "a curve does not name its coin: it is opened from its coin",
        ))?;
        if curve_of(&coin) != Some(at.pool) {
            return Err(Refusal::Degenerate("the curve is not this coin's"));
        }
        crate::spl_mint(accounts, &coin)?;
        let vault = pda::ata(&at.pool, &TOKEN_PROGRAM, &coin)
            .ok_or(Refusal::Degenerate("the curve's vault has no address"))?;
        Ok(Arc::new(Opened {
            key: at.pool,
            coin,
            vault,
            state,
            wrong: self.wrong,
        }))
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // A curve has no vaults a bound could read.
            max_impact_bps: 0,
            caps: CAP_EXACT_OUT_PINNED,
            rules: &RULES,
        }
    }
}

/// A curve, opened: its address, its coin, the vault of its coin, derived
/// once, and its state.
#[derive(Debug, Clone, Copy)]
struct Opened {
    key: Address,
    coin: Address,
    vault: Address,
    state: CurveState,
    wrong: Option<Wrong>,
}

impl Opened {
    fn direction(&self, input: &Address) -> Result<Direction, Refusal> {
        self.pair().direction(input).ok_or(Refusal::NotThePool)
    }

    fn swapped(&self, q: &Query<'_>) -> Result<Swapped, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        self.state.swap(self.direction(&q.input)?, q.amount, q.mode)
    }

    fn quoted(swapped: &Swapped) -> Quoted {
        Quoted {
            amount: swapped.amount,
            fee_amount: swapped.fee,
            fee_mint: WRAPPED_SOL_MINT,
            walk_steps: None,
        }
    }

    /// The honest leg of a request whose mints are the pool's.
    fn build(&self, req: &LegReq, direction: Direction) -> Result<Leg, Decline> {
        let pair = self.pair();
        if req.pays_another_wallet() && !INFO.pays_another_wallet(&pair, &req.input) {
            return Err(Decline::Recipient("a sale pays the signer's own SOL"));
        }
        if req.mode == Mode::ExactOut && !INFO.pins(&pair, &req.input) {
            return Err(Decline::ExactOutShape("a sale's output is not pinned"));
        }
        if self.state.complete {
            return Err(COMPLETE.into());
        }
        // The coin's account of the leg: the recipient's on a buy, the
        // trader's on a sale. The SOL side is the trader's own lamports.
        let holder = match direction {
            Direction::Buy => req.recipient,
            Direction::Sell => req.trader,
        };
        let coin_account = pda::ata(&holder, &TOKEN_PROGRAM, &self.coin).ok_or(Decline::Layout(
            "the coin's account of the wallet has no address",
        ))?;
        let (source, destination) = match direction {
            Direction::Buy => (req.trader, coin_account),
            Direction::Sell => (coin_account, req.trader),
        };
        let (op, amount, limit) = match (direction, req.mode) {
            (Direction::Buy, Mode::ExactIn) => (BUY_EXACT_IN, req.amount_in, req.min_out()),
            (Direction::Buy, Mode::ExactOut) => (BUY_EXACT_OUT, req.amount_out, req.max_in()),
            (Direction::Sell, _) => (SELL_EXACT_IN, req.amount_in, req.min_out()),
        };
        let mut data = vec![op];
        data.extend_from_slice(&amount.to_le_bytes());
        data.extend_from_slice(&limit.to_le_bytes());
        Ok(Leg {
            swap: Instruction {
                program_id: PROGRAM,
                accounts: vec![
                    AccountMeta::new(self.key, false),
                    AccountMeta::new(self.vault, false),
                    AccountMeta::new_readonly(self.coin, false),
                    AccountMeta::new(req.trader, true),
                    AccountMeta::new(coin_account, false),
                    AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
                    AccountMeta::new_readonly(TOKEN_PROGRAM, false),
                ],
                data,
            },
            amount_in_at: (req.mode == Mode::ExactIn).then_some(AMOUNT_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![TokenAccount {
                address: coin_account,
                owner: holder,
                mint: self.coin,
                token_program: TOKEN_PROGRAM,
            }],
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS,
        })
    }
}

impl Pool for Opened {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The coin, then native SOL.
    fn pair(&self) -> Pair {
        Pair {
            base: Side {
                mint: self.coin,
                token_program: TOKEN_PROGRAM,
                native: false,
            },
            quote: Side {
                mint: WRAPPED_SOL_MINT,
                token_program: TOKEN_PROGRAM,
                native: true,
            },
        }
    }

    /// Nothing: the price is in the curve's own account.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        Vec::new()
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let quoted = self.swapped(q).map(|swapped| Self::quoted(&swapped));
        wrong::quote(self.wrong, q.mode, quoted)
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let direction = self.direction(&q.input)?;
        let exact_in = Query {
            mode: Mode::ExactIn,
            ..*q
        };
        if wrong::spot_by_depth(self.wrong, || self.quote(&exact_in).err()) {
            return Err(Refusal::NoDepth);
        }
        let fee = wrong::spot_fee(self.wrong, self.state.fee_bps);
        self.state.at_spot(direction, q.amount, q.mode, fee)
    }

    /// The curve as the swap leaves it: a buy of its last token completes
    /// it.
    fn quote_after(&self, q: &Query<'_>) -> Option<After> {
        Some(self.swapped(q).map(|swapped| {
            let after = Opened {
                state: swapped.after,
                ..*self
            };
            (Self::quoted(&swapped), Arc::new(after) as Arc<dyn Pool>)
        }))
    }

    fn trader_needs(&self, trader: &Address) -> Vec<Address> {
        match *trader == crate::JUDGED_TWICE {
            true => vec![crate::standing(trader)],
            false => Vec::new(),
        }
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let leg = self.leg_shape(req, accounts, clock)?;
        if req.trader == crate::UNSERVED_TWICE {
            return Err(Decline::Trader("not a wallet the curve serves"));
        }
        if req.trader == crate::JUDGED_TWICE {
            crate::judged(&req.trader, accounts)?;
        }
        Ok(leg)
    }

    /// The leg, the wallet not judged.
    fn leg_shape(&self, req: &LegReq, _: &dyn Accounts, _: &Clock) -> Result<Leg, Decline> {
        let pair = self.pair();
        let direction = match (pair.direction(&req.input), pair.other(&req.input)) {
            (Some(direction), Some(output)) if output.mint == req.output => direction,
            _ => return Err(Decline::Layout("the mints are not the pool's")),
        };
        wrong::leg(self.wrong, req, &[], |req| self.build(req, direction))
    }

    /// The curve at its new state, its coin and its vault kept: the
    /// address it was derived at, and its vault's, hold at every state.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        let reopened = || -> Result<Arc<dyn Pool>, Refusal> {
            let account = accounts.owned(&self.key, &PROGRAM)?;
            let state = CurveState::decode(&account.data)
                .ok_or(Refusal::Degenerate("the account is not a curve"))?
                .priced()?;
            crate::spl_mint(accounts, &self.coin)?;
            Ok(Arc::new(Opened { state, ..*self }))
        };
        Some(reopened())
    }
}
