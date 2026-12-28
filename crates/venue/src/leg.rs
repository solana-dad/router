//! **A leg: one swap on one pool, as instructions.**
//!
//! A module builds the venue's own instruction for a swap and says, in so
//! many fields, everything the code around it needs: which instruction is
//! the venue's, where its input amount sits, which accounts it takes from
//! and pays into, which token accounts must exist, what the venue itself
//! wants run first. Nothing is left for the assembler to guess from the
//! bytes.
//!
//! What a leg does NOT carry is what every leg shares: creating token
//! accounts, wrapping and unwrapping SOL, the compute budget, the `swap`
//! program's instruction around a route. Those are the assembler's, once
//! per transaction.
//!
//! A leg never signs and never names a signer other than the trader and the
//! payer of its request. The recipient never signs.

use solana_address::Address;
use solana_instruction::Instruction;

use crate::quote::{Mode, Refusal, Walk};

/// A leg to build: who trades, who receives, what goes in and out, and the
/// amounts the quote priced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LegReq {
    /// Whose accounts the leg spends from. The trader signs.
    pub trader: Address,
    /// **Who receives**: the wallet that owns the account the leg pays
    /// into. The trader, or another wallet.
    ///
    /// For another wallet the leg pays into that wallet's token account,
    /// and the trader's own account of the output mint receives nothing.
    /// Where the venue cannot do that
    /// ([`Info::pays_another_wallet`](crate::Info::pays_another_wallet) is
    /// false: its program pays only the signer, or the output is native
    /// SOL) the module declines with [`Decline::Recipient`] and builds
    /// nothing: a leg that would revert on chain, or pay the wrong wallet,
    /// is never returned.
    pub recipient: Address,
    /// Who pays the transaction, and the rent of what it creates.
    pub payer: Address,
    /// The mint the trader gives.
    pub input: Address,
    /// The mint the recipient receives.
    pub output: Address,
    /// [`Mode::ExactIn`]: what the trader gives, exactly.
    /// [`Mode::ExactOut`]: the quoted input; the instruction's ceiling is
    /// [`LegReq::max_in`].
    pub amount_in: u64,
    /// [`Mode::ExactIn`]: the quoted output; the instruction's minimum is
    /// [`LegReq::min_out`]. [`Mode::ExactOut`]: what the recipient receives,
    /// exactly.
    pub amount_out: u64,
    /// The tolerance between the quote and the transaction, in basis
    /// points. Past 10,000 it counts as 10,000.
    pub slippage_bps: u32,
    /// [`Mode::ExactOut`] asks for the venue's instruction that pins the
    /// output. A venue that has none on this side
    /// ([`Info::pins`](crate::Info::pins) is false) declines with
    /// [`Decline::ExactOutShape`]; whoever must deliver an exact output
    /// there sends a [`Mode::ExactIn`] leg and hands it its ceiling.
    pub mode: Mode,
    /// The quote's [`Quoted::walk_steps`](crate::Quoted::walk_steps), for the
    /// compute a walking leg declares.
    pub walk_steps: Option<u16>,
    /// The same [`Walk`] the quote was asked with.
    pub walk: Walk,
}

/// The whole, in basis points: a slippage past it counts as it.
const BPS: u128 = 10_000;

/// **An output lowered by a slippage**: `⌊amount_out · (10,000 − bps) /
/// 10,000⌋`, the least an exact-in swap may deliver. The rule of
/// [`LegReq::min_out`], for whoever has the two numbers and no request: a
/// quote's threshold is this number.
pub fn min_out(amount_out: u64, slippage_bps: u32) -> u64 {
    let keep = BPS - u128::from(slippage_bps).min(BPS);
    // Never above `amount_out`: it fits.
    (u128::from(amount_out) * keep / BPS) as u64
}

/// **An input raised by a slippage**: `⌊amount_in · (10,000 + bps) /
/// 10,000⌋`, at most `u64::MAX`: the most an exact-out swap may take. The
/// rule of [`LegReq::max_in`].
pub fn max_in(amount_in: u64, slippage_bps: u32) -> u64 {
    let more = BPS + u128::from(slippage_bps).min(BPS);
    u64::try_from(u128::from(amount_in) * more / BPS).unwrap_or(u64::MAX)
}

impl LegReq {
    /// `true` when the leg is built for a wallet other than the trader's.
    pub fn pays_another_wallet(&self) -> bool {
        self.recipient != self.trader
    }

    /// **The least a [`Mode::ExactIn`] leg may deliver**: `amount_out`
    /// lowered by the slippage, `⌊amount_out · (10,000 − bps) / 10,000⌋`.
    ///
    /// The one rule of the limit a venue's instruction carries: it is the
    /// request's own, zero included, wherever the venue's program takes
    /// it. A module starts from this number and an assembler computes the
    /// same one, so neither reads it back from the other's bytes. A
    /// module moves it only where its venue's program refuses it (a
    /// minimum of zero, on an instruction that takes none), or where its
    /// program's check reads another number than what the trader
    /// receives: a venue whose check reads a release that can exceed what
    /// reaches the trader writes the minimum plus the most it can fall
    /// short. The page of its crate says exactly where. A rent the venue
    /// takes beside the swap is not such a reason: the leg declares it
    /// ([`Leg::payer_rent`]).
    pub fn min_out(&self) -> u64 {
        min_out(self.amount_out, self.slippage_bps)
    }

    /// **The most a [`Mode::ExactOut`] leg may take**: `amount_in` raised
    /// by the slippage, `⌊amount_in · (10,000 + bps) / 10,000⌋`, at most
    /// `u64::MAX`. The same one rule as [`LegReq::min_out`].
    pub fn max_in(&self) -> u64 {
        max_in(self.amount_in, self.slippage_bps)
    }
}

/// A token account a leg needs to exist before it runs: the trader's, the
/// recipient's for the output, and any other the venue's instruction names
/// and does not create itself (a fee recipient's, the pool's own).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TokenAccount {
    pub address: Address,
    pub owner: Address,
    pub mint: Address,
    pub token_program: Address,
}

/// The leg, built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leg {
    /// The venue's own instruction: what a direct swap sends, and what the
    /// `swap` program invokes for this step of a route.
    pub swap: Instruction,
    /// Where the input amount sits in `swap.data` (a little-endian `u64`),
    /// for a leg inside a route: the `swap` program writes there what the
    /// leg before it delivered. `None` for data that must go verbatim: a
    /// [`Mode::ExactOut`] leg, whose instruction pins its output and takes
    /// what that costs.
    pub amount_in_at: Option<u16>,
    /// The mask the venue's program reads its input amount through, where
    /// its data carries `amount ^ mask` at
    /// [`amount_in_at`](Self::amount_in_at) and not the amount itself: the
    /// `swap` program then writes what the leg before delivered masked
    /// the same way (a `RUNNING_IN` patch with XOR). `None`, as on every
    /// venue whose amount is written plain, writes it as it is. It says
    /// nothing of any other number in the data: a floor the venue's row
    /// lets the program write is written as the row's rule says. Only with
    /// a place for the input: `None` where `amount_in_at` is.
    pub amount_in_mask: Option<u64>,
    /// The account `swap` takes from: the trader's token account, or the
    /// trader's wallet where the side is native SOL
    /// ([`Side::native`](crate::Side::native)).
    pub source: Address,
    /// The account `swap` pays into: the recipient's token account, or the
    /// trader's wallet where the side is native SOL.
    pub destination: Address,
    pub input_token_program: Address,
    pub output_token_program: Address,
    /// The instructions the venue needs run before `swap`, at the top
    /// level of the transaction: its own (creating an account the venue
    /// keeps for each trader is one), and a transfer of lamports by which
    /// the payer pays ahead what the venue's program would take from the
    /// trader. Never token-account creation or a wrap: those are the
    /// assembler's.
    pub before: Vec<Instruction>,
    /// The token accounts the leg's own instructions must find when they
    /// run, whoever owns them. The rule is the assembler's: ahead of the
    /// leg's instructions it sends, for every one of them, an instruction
    /// that creates the account if it is missing, and leaves that
    /// instruction out only for an account it holds as there. The leg's
    /// numbers are of a swap that finds them all.
    ///
    /// Leaving one out for an account that is missing is not always a
    /// refusal. A venue's program may create the account by itself: the
    /// wallet that signs the swap then pays its rent, and the swap burns
    /// the compute of that creation, tens of thousands of units where the
    /// proofs measured it, which no number of the leg's declares.
    pub token_accounts: Vec<TokenAccount>,
    /// The most lamports the leg's own instructions (`before` and `swap`)
    /// take as rent on top of the swap's amounts: an account the venue
    /// creates, an account it extends. They are the payer's. Where the
    /// venue's program takes them from the wallet that signs the swap and
    /// the payer is another wallet, the leg has the payer pay them ahead
    /// of the swap (`before`), and the trader gives and receives the
    /// swap's amounts and nothing else. Exact where the caller holds what
    /// decides it, a ceiling where it does not.
    pub payer_rent: u64,
    /// Of [`payer_rent`](Self::payer_rent), what the leg's `before`
    /// instructions pay, ahead of the swap: an account the venue keeps
    /// for each trader created there, a transfer by which the payer pays
    /// ahead what the venue's program would take. The rest is what the
    /// `swap` instruction itself takes from the payer
    /// ([`rent_in_swap`](Self::rent_in_swap)), and only that is what a
    /// program that measures the payer's lamports across that
    /// instruction sees them fall by: rent paid ahead never reaches it.
    /// An assembler lets the swap's checks go by that part alone. Never
    /// more than `payer_rent`; zero for a leg with no `before`.
    pub rent_ahead: u64,
    /// The compute units the leg's own instructions (`before` and `swap`)
    /// are declared at: the module's model of what they burn, with no
    /// room in it for what a transaction carries beside them. The
    /// creation of a token account burns compute also where the account
    /// is there, and the assembler counts each one. The margin for what a
    /// model misses is the assembler's, over the sum of a transaction;
    /// the proof on the venue's program says how far the program's burn
    /// is from the model.
    ///
    /// A leg that walks is declared from the turns its quote walked
    /// ([`LegReq::walk_steps`]), however many: the sum is the model's,
    /// also where it is more than a transaction has, and whether a
    /// transaction declared that high is sent is the assembler's rule.
    /// Built without them it declares the most a transaction has,
    /// 1,400,000: an assembler reads that number as "not known", and
    /// makes it the transaction's limit.
    pub compute_units: u32,
}

impl Leg {
    /// **The rent the `swap` instruction itself takes from the payer**:
    /// [`payer_rent`](Self::payer_rent) less what `before` pays ahead
    /// ([`rent_ahead`](Self::rent_ahead)). The most the payer's lamports
    /// fall by inside that instruction beside the swap's own amounts.
    pub fn rent_in_swap(&self) -> u64 {
        self.payer_rent.saturating_sub(self.rent_ahead)
    }
}

/// Why a leg is not built. The labels are fixed strings: callers count
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decline {
    /// The request does not fit the pool (its mints), or the pool's own
    /// fields say it cannot trade this way.
    Layout(&'static str),
    /// The venue's config does not carry what the leg needs.
    Config(&'static str),
    /// The venue has no instruction that pins the output on this side.
    ExactOutShape(&'static str),
    /// The venue cannot pay the recipient of the request: only the wallet
    /// that signs.
    Recipient(&'static str),
    /// An account the leg reads is not held by the caller.
    NotHeld(Address),
    /// An account the leg reads is not on chain.
    Absent(Address),
    /// The venue does not serve a wallet of the request at what the pool
    /// quotes: it refuses that wallet, or prices it apart. It says nothing
    /// of the pool, whose leg for another wallet builds.
    Trader(&'static str),
}

impl Decline {
    pub const LABELS: [&'static str; 7] = [
        "layout",
        "config",
        "exact_out_shape",
        "recipient",
        "not_held",
        "absent",
        "trader",
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Decline::Layout(_) => "layout",
            Decline::Config(_) => "config",
            Decline::ExactOutShape(_) => "exact_out_shape",
            Decline::Recipient(_) => "recipient",
            Decline::NotHeld(_) => "not_held",
            Decline::Absent(_) => "absent",
            Decline::Trader(_) => "trader",
        }
    }
}

impl std::fmt::Display for Decline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Decline::Layout(s) => write!(f, "layout: {s}"),
            Decline::Config(s) => write!(f, "venue config: {s}"),
            Decline::ExactOutShape(s) => write!(f, "exact-out: {s}"),
            Decline::Recipient(s) => write!(f, "recipient: {s}"),
            Decline::NotHeld(k) => write!(f, "{k} is not held"),
            Decline::Absent(k) => write!(f, "{k} is not on chain"),
            Decline::Trader(s) => write!(f, "trader: {s}"),
        }
    }
}

impl std::error::Error for Decline {}

/// A leg read an account through [`Accounts`](crate::Accounts) and it was
/// not there, or read the pool's state and it does not trade: the same
/// answer, as a decline.
///
/// No refusal becomes [`Decline::ExactOutShape`] or [`Decline::Recipient`]:
/// those two say what the venue's program cannot do
/// ([`Info::pins`](crate::Info::pins),
/// [`Info::pays_another_wallet`](crate::Info::pays_another_wallet)), and a
/// module answers them itself, from its descriptor, before it reads
/// anything. None becomes [`Decline::Trader`] either: a quote knows no
/// wallet.
impl From<Refusal> for Decline {
    fn from(r: Refusal) -> Decline {
        match r {
            Refusal::NotHeld(k) => Decline::NotHeld(k),
            Refusal::Absent(k) => Decline::Absent(k),
            Refusal::NotThePool => Decline::Layout("the input mint is not one of the pool's"),
            Refusal::Inactive(why) | Refusal::Degenerate(why) | Refusal::Unsupported(why) => {
                Decline::Layout(why)
            }
            Refusal::NoDepth => Decline::Layout("the pool cannot fill this amount"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// Where a decline's label sits in [`Decline::LABELS`]. The `match` has
    /// no wildcard: a variant added without a place here does not compile.
    fn place(d: &Decline) -> usize {
        match d {
            Decline::Layout(_) => 0,
            Decline::Config(_) => 1,
            Decline::ExactOutShape(_) => 2,
            Decline::Recipient(_) => 3,
            Decline::NotHeld(_) => 4,
            Decline::Absent(_) => 5,
            Decline::Trader(_) => 6,
        }
    }

    /// The list of labels and the labels the variants answer are one list,
    /// with no label twice and none left over.
    #[test]
    fn the_labels_are_the_variants_one_each() {
        let every = [
            Decline::Layout("x"),
            Decline::Config("x"),
            Decline::ExactOutShape("x"),
            Decline::Recipient("x"),
            Decline::NotHeld(key(1)),
            Decline::Absent(key(1)),
            Decline::Trader("x"),
        ];
        let mut seen = [false; Decline::LABELS.len()];
        for d in &every {
            assert_eq!(Decline::LABELS[place(d)], d.label(), "{d}");
            seen[place(d)] = true;
        }
        assert!(seen.iter().all(|&s| s), "a label no variant answers");
        let mut unique = Decline::LABELS.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), Decline::LABELS.len());
    }

    #[test]
    fn a_decline_reads_as_a_sentence() {
        assert_eq!(
            Decline::Recipient("the program pays only the signer").to_string(),
            "recipient: the program pays only the signer"
        );
        assert_eq!(
            Decline::NotHeld(key(1)).to_string(),
            format!("{} is not held", key(1))
        );
    }

    /// A refusal keeps its account or its reason, and none of them turns
    /// into one of the two declines a module answers from its descriptor.
    #[test]
    fn a_refusal_becomes_the_decline_that_says_the_same() {
        assert_eq!(
            Decline::from(Refusal::NotHeld(key(1))),
            Decline::NotHeld(key(1))
        );
        assert_eq!(
            Decline::from(Refusal::Absent(key(2))),
            Decline::Absent(key(2))
        );
        assert_eq!(
            Decline::from(Refusal::Inactive("closed")),
            Decline::Layout("closed")
        );
        assert_eq!(
            Decline::from(Refusal::Degenerate("odd")),
            Decline::Layout("odd")
        );
        // An unknown curve type refuses an exact-in swap too: it is not a
        // word about exact-out.
        assert_eq!(
            Decline::from(Refusal::Unsupported("a curve type")),
            Decline::Layout("a curve type")
        );
        for r in [
            Refusal::NotHeld(key(1)),
            Refusal::Absent(key(1)),
            Refusal::NotThePool,
            Refusal::Inactive("x"),
            Refusal::NoDepth,
            Refusal::Unsupported("x"),
            Refusal::Degenerate("x"),
        ] {
            let label = Decline::from(r).label();
            assert!(
                label != "exact_out_shape" && label != "recipient" && label != "trader",
                "{label}"
            );
        }
    }

    fn request(amount_in: u64, amount_out: u64, slippage_bps: u32) -> LegReq {
        LegReq {
            trader: key(1),
            recipient: key(1),
            payer: key(1),
            input: key(2),
            output: key(3),
            amount_in,
            amount_out,
            slippage_bps,
            mode: Mode::ExactIn,
            walk_steps: None,
            walk: Walk::WIDEST,
        }
    }

    #[test]
    fn a_request_for_the_trader_is_not_for_another_wallet() {
        let mut req = request(10, 20, 50);
        assert!(!req.pays_another_wallet());
        // Another payer is not another recipient.
        req.payer = key(4);
        assert!(!req.pays_another_wallet());
        req.recipient = key(5);
        assert!(req.pays_another_wallet());
    }

    /// Both limits round down, and each reads its own amount. On the
    /// border: 9,999 lowered by one basis point is 9,998.0001, and raised
    /// is 9,999.9999.
    #[test]
    fn the_limits_round_down_and_stop_at_the_whole() {
        let r = request(9_999, 9_999, 1);
        assert_eq!(r.min_out(), 9_998);
        assert_eq!(r.max_in(), 9_999);
        let r = request(40_000, 9_900, 100);
        assert_eq!(r.min_out(), 9_801);
        assert_eq!(r.max_in(), 40_400);
        // No slippage: the quote itself.
        let r = request(40_000, 9_900, 0);
        assert_eq!((r.min_out(), r.max_in()), (9_900, 40_000));
        // The whole, and past it: nothing is the least, twice is the most.
        for bps in [10_000, 10_001, u32::MAX] {
            let r = request(40_000, 9_900, bps);
            assert_eq!((r.min_out(), r.max_in()), (0, 80_000), "{bps}");
        }
        // The largest amounts do not wrap: the ceiling stops at a u64.
        let r = request(u64::MAX, u64::MAX, 5_000);
        assert_eq!(r.min_out(), u64::MAX / 2);
        assert_eq!(r.max_in(), u64::MAX);
        let r = request(u64::MAX, u64::MAX, 0);
        assert_eq!((r.min_out(), r.max_in()), (u64::MAX, u64::MAX));
    }

    /// The rule with its two numbers and no request: the same rounding,
    /// the same stop at the whole and at a u64.
    #[test]
    fn the_limits_are_a_rule_of_two_numbers() {
        for (amount, bps, least, most) in [
            (9_999u64, 1u32, 9_998u64, 9_999u64),
            (1_000_000, 50, 995_000, 1_005_000),
            (40_000, 100, 39_600, 40_400),
            (40_000, 0, 40_000, 40_000),
            (40_000, 10_000, 0, 80_000),
            (40_000, 10_001, 0, 80_000),
            (40_000, u32::MAX, 0, 80_000),
            (u64::MAX, 5_000, u64::MAX / 2, u64::MAX),
            (0, 50, 0, 0),
        ] {
            assert_eq!(min_out(amount, bps), least, "{amount} {bps}");
            assert_eq!(max_in(amount, bps), most, "{amount} {bps}");
        }
        // A request's limits are these, each on its own amount.
        let r = request(40_000, 9_900, 100);
        assert_eq!(
            (r.min_out(), r.max_in()),
            (min_out(9_900, 100), max_in(40_000, 100))
        );
    }
}
