//! **What a search remembers between two asks.** A memo is a value its
//! owner makes and hands to [`route::quote`](crate::route::quote), one an
//! engine: never a `static`, and two engines share nothing. With the
//! feature `cache` it is a part of the ledger of bytes, `search.routes`.
//!
//! **The route memo** ([`RouteCache`]): the pool sequences an ask was
//! answered with, kept by the whole question and handed to the next ask
//! of the same question, which prices them again on the state of its
//! moment instead of searching.
//!
//! - **The question** ([`Question`]) is the whole ask but its amount's
//!   last digits: the two mints, the mode, the band of the amount (eight
//!   a doubling, [`band`]), the venues, the steps, the keys reserved,
//!   whether it may split, the limits the guard holds it to, and exact
//!   out the slippage (what a route spends is read at it). Two asks that
//!   differ in any of them never share an entry. What it leaves out a hit
//!   reads from its own ask: the work and the deadline it is priced
//!   within (a search they cut is not kept), and exact in the slippage,
//!   which sets only the threshold of what is served.
//! - **An entry** holds what the search found, never a number to serve:
//!   the route served first, then the best others of two or three steps
//!   the search priced, [`ROUTES`] in all; for a cycle, after those that
//!   pay, the best that lose, [`LOSING_CYCLES`] of them. Each step is a
//!   pool by its number and its life, its address hashed to eight bytes
//!   (a number the market gave another pool since is not the pool kept,
//!   but for one in 2⁶⁴ whose address hashes alike: of the same pair it is
//!   priced on its own state and held to the guard as any pool, of another
//!   its step pays a mint other than the one kept and the entry does not
//!   hold), and the mint it goes to.
//! - **It is good** while the market numbers the two mints as it did, the
//!   epochs of the two and of every mint in the middle of a route kept
//!   that is not a hub hold, every pool kept is still the pool of its
//!   number, and the market's head is at most
//!   [`AGE_SLOTS`] past the head the search was made at. A hub's epoch is
//!   not watched: its pools come and go every slot, and a route through a
//!   hub is priced again whole.
//! - **A hit** prices every pool of the pair and every route kept, each by
//!   its module on the state the market pins, holds each leg of a route
//!   between two hubs to the outlier checks of all the leg's pools (a
//!   route whose pool there is set aside is dropped), holds the routes to
//!   the guard and asks whether they build, as a search does: what it
//!   serves is what it priced now. Asked for more than the entry was
//!   searched at, it serves only where the yield per unit stays within
//!   [`YIELD_BPS`] of the entry's first route priced again at its own
//!   amount, and only above [`YIELD_ATOMS`] atoms, where a basis point is
//!   one an integer can tell ([`yield_holds`]). A hit that serves nothing,
//!   or not within the yield, is a search. A cycle whose routes kept all
//!   price, and none pays, answers `no_cycle`.
//! - **Four steps are never served from it**: a route of four steps is
//!   served only where no shorter route passes, and only a search of the
//!   shorter tiers tells that on the state of its moment (a pool's fee
//!   or depth moves no epoch). An ask served on four steps is not kept,
//!   and an entry keeps routes of at most [`STEPS`].
//!
//! **Bounded and never full**: the memo holds at most its bound in
//! entries, each [`ENTRY_BYTES`] (1,176 bytes, most of it the 48 steps an
//! entry has room for: the part's bound holds about 25,000 entries at a
//! budget of 8 GiB, 57,000 at its largest, where the design counted
//! about 400 bytes an entry), and with every place taken it forgets
//! its least fresh entry to keep a new one: the one kept or recalled the
//! longest ago, found in a list of the places in the order they were
//! used, never by reading every place. It is never cleared whole, never a
//! `static`: a router that makes two engines makes two memos, and they
//! share nothing. Nothing answered depends on an entry: a miss, an entry
//! forgotten or one that no longer holds is a search.

mod routes;
mod shapes;
pub use routes::*;
