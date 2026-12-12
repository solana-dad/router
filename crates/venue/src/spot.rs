//! **The spot price: what an amount is worth on a pool before a swap moves
//! it.**
//!
//! A quote says what a swap pays, and a swap pays less for each atom the
//! more it takes. [`Pool::at_spot`](crate::Pool::at_spot) says what the same
//! amount would pay if every atom of it were paid as the first one is. The
//! two together say how far a swap moves its pool: it is the reference a
//! trade's price impact is measured against.
//!
//! # The rate
//!
//! The spot rate of a pool, for the mint that goes in, is **what an
//! exact-in quote pays for an atom as its amount goes to nothing**, on the
//! state the caller holds: the slope at zero of the venue's own formula
//! with its roundings left out, the venue's fees at that state taken.
//!
//! - It is not a mid price. Each direction has its own, and the two differ
//!   by the fees at least.
//! - It is not a price the pool stores where nothing trades at it. On a
//!   pool that walks it is the price at which the next atom trades that
//!   way: the next range with liquidity, or the orders resting at a tick,
//!   where the range the price is in has none.
//! - A fee of the venue that depends on the size of the swap is the fee
//!   of a swap of no size: the first step's rate, on a pool whose rate
//!   moves along a walk.
//! - What a mint withholds on a transfer is not the pool's price, and is
//!   known to the atom for any amount: it is no part of the rate. An
//!   answer takes it as it is charged at the amount (below).
//! - Where the venue's arithmetic rounds a fee or an amount on each swap
//!   (a fee rounded up to an atom, a swap priced on an atom less than it
//!   was given), the rate has none of it: those are atoms of a swap, not a
//!   price.
//!
//! # The answer
//!
//! No ratio leaves a module: the rate of two reserves and a fee fits no
//! integer, and two callers would round it two ways. The call takes a
//! quote's [`Query`](crate::Query) and answers an amount:
//!
//! | `mode` | `amount` is | the answer |
//! |---|---|---|
//! | [`Mode::ExactIn`](crate::Mode::ExactIn) | of the input | what it would pay at the spot rate: `⌈amount · rate⌉` |
//! | [`Mode::ExactOut`](crate::Mode::ExactOut) | of the output | what it would cost at the spot rate: `⌊amount / rate⌋` |
//!
//! The rate is taken whole from the state (reserves and the two halves of
//! a fee, a `√P` squared in 256 bits), multiplied by the amount and
//! rounded once. There is no floating point in it. Both amounts are the
//! trader's, as a quote's are.
//!
//! **An answer is never less than a swap of that amount would be paid if
//! it did not move the price.** That is what makes it a reference: an
//! impact measured against it is never under what the swap lost to its
//! own size. So of what depends on the size of a swap:
//!
//! - a fee that can only grow with size is taken at no size, and its
//!   growth reads as impact;
//! - a fee that can fall with size is taken at the amount asked. What a
//!   mint withholds on a transfer is one: it has a maximum, and past it
//!   the share falls. The answer takes the mint's own fee for the amount
//!   each side really moves: of the amount sent in what arrives is
//!   priced at the rate, and of what the pool sends what is left is the
//!   answer; for an amount of the output, the least sent that leaves it,
//!   and the least sent in that leaves the pool its cost;
//! - where a module cannot do that, its page states the exception, with
//!   its exact bound, and so does the guard's
//!   (`dad_search::guard`). There are three: a fee that falls along a
//!   walk; a second pool a swap goes on to; and a fee the venue's program
//!   rounds down, which the pool declares itself (below).
//!
//! # The small-trade bound
//!
//! Where a venue's program rounds a fee down, a swap keeps what the
//! rounding leaves: under an atom of the fee's mint for each part of the
//! fee it rounds, which is worth more than an atom of the output where an
//! atom of that mint is. A small swap can then be paid over the answer,
//! and the rate cannot take it: it is no share of the amount. The pool
//! declares it
//! ([`Pool::small_trade_bound`](crate::Pool::small_trade_bound)): for an
//! amount of the input, the most a swap of it is paid over the
//! answer; for an amount of the output, the most a swap that pins it
//! takes under the answer. It is the module's formula at the amount and
//! on the state held, as its page states it: what the rounding leaves at
//! that amount where the module can tell it without pricing the swap,
//! the most it can leave where it cannot, and nothing from the amount
//! where the pool's own impact covers the rounding, where the module
//! knows that amount. A module that declares nothing declares nothing
//! beats its answer.
//!
//! A caller that measures a trade against the answers reads the bound
//! with them: what an amount is worth through a pool is its answer and
//! the bound together, the most a swap of it is paid
//! (`dad_search::guard`).
//!
//! What follows from it:
//!
//! - **Never worse than a swap.** The rounding is toward the trader both
//!   ways: an exact-in quote of an amount pays no more than the spot
//!   answer for it, and a pinned swap takes no less, outside the stated
//!   exceptions and the bound a pool declares.
//! - **One rate, rounded once.** Between the amounts the pool itself
//!   moves, every answer is the exact rounding of its amount at one rate.
//!   Where no mint withholds those are the trader's amounts: twice the
//!   amount is twice the answer, an atom of rounding apart, until it
//!   saturates. Where one does, an amount of which nothing arrives is
//!   worth nothing.
//! - **Saturating.** An answer past [`u64::MAX`] is [`u64::MAX`]: more
//!   than any swap pays, since no balance holds more, and less than the
//!   amount is worth. It is "this much at least", not a number: a caller
//!   that measures against it reads under what is so, and takes the most
//!   a u64 holds as no answer (`dad_search::guard`).
//! - **Both ways on every side.** [`Mode::ExactOut`](crate::Mode::ExactOut)
//!   here is arithmetic on the same rate, not the venue's pinned-output
//!   instruction: it is answered whether or not the venue pins that side
//!   ([`Info::pins`](crate::Info::pins)), and the mode is never why there
//!   is no number. Its answer can be zero: an output worth under an atom
//!   of the input.
//! - **A route's price is each pool's answer fed to the next**: the
//!   exact-in answers forward from what the trade gives, and the
//!   exact-out answers backward from what it receives. Forward is never
//!   under the truth. Backward is the same where the answers are
//!   proportional to the amount, and under it across a mint whose fee
//!   falls with size, wherever it is on a route: a caller reads forward,
//!   and backward only where the forward answer is cut and no mint of the
//!   route withholds (`dad_search::guard`).
//!
//! # Refusals
//!
//! Whether there is a number depends on the pool's state and on the mint,
//! never on the amount but for zero, and never on the mode:
//!
//! | [`Refusal`](crate::Refusal) | When |
//! |---|---|
//! | `degenerate` | An amount of zero, answered first as a quote answers it; a state or an account that does not read as the venue's. |
//! | `not_the_pool` | The input mint is not one of the pool's. |
//! | `not_held`, `absent` | An account the rate is read from, with its address: one a quote of that direction reads too. |
//! | `inactive` | The pool does not trade now. |
//! | `unsupported` | A kind of pool, a curve or a mint the module does not price. |
//! | `no_depth` | The pool has nothing to trade that way at any amount: no liquidity at all in that direction (an empty reserve, no range with liquidity in the arrays the walk has), or a fee that leaves nothing of what it pays. |
//!
//! A pool that cannot fill `amount` still has a spot rate: `no_depth` is
//! never about the amount here. A quote refused for what the pool is
//! (`inactive`, `unsupported`, an account `not_held` or `absent`, a state
//! that is `degenerate`) is a spot answer refused the same way. It does
//! not go the other way for depth: a pool whose every quote is `no_depth`,
//! or pays nothing, can have a rate all the same, the price its next atom
//! would trade at. A pool of one atom has one.
//!
//! # What it costs
//!
//! It reads no account a quote of the same direction does not read,
//! allocates nothing, and derives no address a quote of the pool does not
//! derive: none on a pool that is followed, inside what its module keeps
//! of the addresses it derived.
//!
//! # What holds it
//!
//! [`check::spot`](crate::check::spot) holds a pool to this page on a
//! ladder of amounts, without a program
//! ([`check::spot_net`](crate::check::spot_net) where a mint withholds): a
//! module calls it in its own tests, and so does the proof that runs the
//! venue's real program. What it holds, and what it cannot:
//!
//! - **the refusals, and that the amount is never why**; that no quote
//!   beats the answer by more than the bound its pool declares for the
//!   amount, and that a pool with no answer declares none; that every
//!   answer it asks for, of the ladder's
//!   amounts, of their doubles and of the amounts an atom either side, is
//!   the exact rounding of one rate, both ways;
//! - **the rate itself, where the pool is deep enough for its quotes to
//!   tell**: two quotes on one curve point to the price before either,
//!   and the answer is held to that price to a part in 16,384. A rate
//!   that leaves a fee out is over it by the fee. It holds nothing of the
//!   rate where no amount of the ladder is worth a million times an
//!   atom's worth and quoted with its double and its quadruple on one
//!   curve ([`SpotHeld::pointed`](crate::check::SpotHeld::pointed) is
//!   then nothing); and it cannot tell a fee under a part in 16,384 from
//!   none;
//! - **not that the quotes are the program's**, nor a rate where the pool
//!   is too shallow to tell, nor an answer at an amount it did not ask:
//!   those are held by a swap run on the venue's program at its quote,
//!   and by the rate worked from what the program states.
