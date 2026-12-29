//! **A leg as a transaction carries it**, for a wallet nobody has: what
//! a route costs is read off legs built for made-up wallets
//! ([`WALLET`], [`RECIPIENT`]), since what a leg names, writes, declares
//! and asks created is the same for every wallet but the wallet's own
//! token accounts, and those are one key each whoever owns them.
//!
//! A [`LegShape`] is one such leg, kept: its module built it once
//! ([`dad_venue::Pool::leg_shape`]) on a pool state, for a direction, a mode,
//! the last leg paying another wallet or not, and the arrays and turns of
//! a pool that walks. A caller that keeps one for each state it holds
//! (a pool's two directions; a walking pool's by its turns) hands them to
//! [`crate::shape_with`] through [`LegShapes`], and a route's cost is then
//! read with no leg built; without one, a leg is built for the route.
//! The amounts are not part of a leg's shape: they move the numbers in
//! its instruction, never its accounts or its length.
//!
//! No venue is asked whether it serves a made-up wallet: nothing is read of
//! it, so nobody knows. A shape measures; the build of a real wallet asks
//! [`dad_venue::Pool::leg`], and never takes a shape's leg for its own.

use dad_venue::{Accounts, Address, Clock, Decline, Leg, LegReq, Pool};

use crate::PlannedStep;

/// The made-up wallet that trades and pays in a route's shape. No key is
/// known for it: it signs nothing, ever.
pub const WALLET: Address = Address::new_from_array(*b"shape: the wallet that trades...");

/// The made-up wallet another recipient is, in a route's shape.
pub const RECIPIENT: Address = Address::new_from_array(*b"shape: the wallet that receives.");

/// The made-up wallet a tip is sent to, in a route's shape.
pub const TIP: Address = Address::new_from_array(*b"shape: the wallet a tip goes to.");

/// **One leg, kept**: what its module built for the made-up wallets, and
/// what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegShape {
    pub req: LegReq,
    pub leg: Leg,
}

impl LegShape {
    /// The leg of `pool`, on what `accounts` hold, built for `req`, whose
    /// wallets are the made-up ones.
    pub fn of(
        pool: &dyn Pool,
        accounts: &dyn Accounts,
        req: &LegReq,
        clock: &Clock,
    ) -> Result<LegShape, Decline> {
        Ok(LegShape {
            req: *req,
            leg: pool.leg_shape(req, accounts, clock)?,
        })
    }

    /// **Whether this leg is the shape of one asked `req`**: the same
    /// wallets, mints, mode, arrays and turns. The amounts and the
    /// slippage only move numbers in the instruction.
    pub fn answers(&self, req: &LegReq) -> bool {
        let a = &self.req;
        (a.trader, a.recipient, a.payer, a.input, a.output)
            == (req.trader, req.recipient, req.payer, req.input, req.output)
            && a.mode == req.mode
            && a.walk == req.walk
            && a.walk_steps == req.walk_steps
    }
}

/// **The legs a caller keeps**: the shape of the leg of `planned` asked
/// `req`, where one is kept that answers it ([`LegShape::answers`]).
pub trait LegShapes {
    fn kept(&self, planned: &PlannedStep<'_>, req: &LegReq) -> Option<&LegShape>;
}

/// No leg kept: each is built.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoneKept;

impl LegShapes for NoneKept {
    fn kept(&self, _planned: &PlannedStep<'_>, _req: &LegReq) -> Option<&LegShape> {
        None
    }
}
