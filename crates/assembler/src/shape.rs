//! **What a route costs as a transaction, before a wallet is known**: the
//! keys it names, the compute it declares, the bytes it loads, its length
//! on the wire, and for an exact-out route what the wallet spends on it
//! ([`Shape`]). A search asks it of every route it serves
//! ([`Buildability`], through [`dad_search::route::Buildable`]), so that
//! no route is served that the build declines.
//!
//! **A shape is a build** for the made-up wallets of [`crate::leg_shape`],
//! with no bytes written: the same legs, the same instructions in the same
//! order, the same budgets and the same limits, by the same code. It
//! counts what a request may add to a transaction at the most: every
//! token account created and declared at the most a creation burns, as
//! for a wallet nothing is known of; every account in the middle of a
//! route closed after it, as for a wallet whose accounts were read absent;
//! a priority fee; and the fee, the tip and another recipient where the
//! request asks for them. It keeps room for the keys a client reserves.
//! It declines what such a build declines, with the same word.
//!
//! **A wallet's build is within its shape**, on keys, bytes on the wire,
//! loaded bytes and instructions: a wallet whose accounts are known to be
//! there creates fewer and closes none of them, one not known closes
//! nothing, one read absent creates what the shape creates and closes what
//! it closes. Its compute is within the shape's but for the bumps of the
//! accounts it creates, which the compute of a creation goes by, 1,500
//! units an address the associated token program tries
//! ([`dad_tx::budget::COMPUTE_UNITS_A_TRY`]): another wallet's addresses
//! are other addresses.

use std::borrow::Cow;
use std::cell::RefCell;

use dad_search::market::{Market, Pinned, PoolId};
use dad_search::route::{Ask, Buildable, Route};
use dad_venue::{Clock, Decline, Leg, LegReq};

use crate::budget::Buffers;
use crate::leg_shape::{LegShapes, NoneKept, RECIPIENT, TIP, WALLET};
use crate::route::{self, Legs};
use crate::swap_ix::{self, SwapConfig};
use crate::{
    budget, exact_out, BuildScratch, Declined, NoFacts, Planned, PlannedStep, Priority, Request,
    Shape, ShapeRequest, Tip,
};
use dad_token::pda::Atas;

/// **What `routes` cost as a transaction**, each leg built for the
/// made-up wallets, every address derived: the build of the routes for
/// them, by the same code, with no bytes written.
pub fn shape(routes: &[Planned<'_>], req: &ShapeRequest<'_>) -> Result<Shape, Declined> {
    shape_in(
        routes,
        req,
        &NoneKept,
        &mut Atas::passing(),
        &mut Buffers::default(),
    )
}

/// **[`shape`] with the legs a caller keeps and its buffers**: a leg
/// `kept` answers is read from it, and any other is built; the made-up
/// wallets' accounts are derived once in `scratch`, as a build's.
pub fn shape_with(
    routes: &[Planned<'_>],
    req: &ShapeRequest<'_>,
    kept: &dyn LegShapes,
    scratch: &mut BuildScratch,
) -> Result<Shape, Declined> {
    shape_in(
        routes,
        req,
        kept,
        &mut scratch.addresses,
        &mut scratch.buffers,
    )
}

fn shape_in(
    routes: &[Planned<'_>],
    req: &ShapeRequest<'_>,
    kept: &dyn LegShapes,
    addresses: &mut Atas,
    buffers: &mut Buffers,
) -> Result<Shape, Declined> {
    let request = made_up(req);
    let (mut assembly, outcome) = route::assemble(routes, &request, &Kept(kept), addresses, true)?;
    let steps = route::steps_of(routes);
    let closed = route::close(&mut assembly, &steps, &request, buffers)?;
    budget::within(
        &closed.counted,
        req.version,
        &closed.config,
        req.reserve_keys,
        true,
    )?;
    let spend = (req.mode == dad_venue::Mode::ExactOut)
        .then(|| {
            steps
                .first()
                .map(|first| exact_out::route(first, req.slippage_bps, outcome.amount_in))
        })
        .flatten();
    let wire = closed.counted.wire_bytes(req.version, &closed.config);
    Ok(Shape {
        // Both held to their limits above: they fit.
        keys: u8::try_from(closed.counted.keys).unwrap_or(u8::MAX),
        compute_units: closed.compute_units,
        loaded_bytes: closed.counted.loaded_bytes,
        wire_bytes: u16::try_from(wire).unwrap_or(u16::MAX),
        spend,
    })
}

/// **The build a shape is**: the made-up wallets, nothing known of their
/// accounts, the most a request adds, no blockhash.
pub fn made_up<'a>(req: &ShapeRequest<'a>) -> Request<'a> {
    Request {
        trader: WALLET,
        recipient: if req.another_recipient {
            RECIPIENT
        } else {
            WALLET
        },
        payer: WALLET,
        mode: req.mode,
        slippage_bps: req.slippage_bps,
        min_profit: None,
        fee: req.fee,
        tip: req.tip.then_some(Tip {
            to: TIP,
            lamports: 1,
        }),
        // A priority fee, which a version 1 header carries in 8 bytes
        // and a version 0 message in an instruction.
        priority: Priority::Total(1),
        wrap_sol: req.wrap_sol,
        version: req.version,
        deploy: req.deploy,
        images: &[],
        blockhash: None,
        wallet: &NoFacts,
        clock: req.clock,
        rent: 0,
    }
}

/// The legs of a shape: kept where the caller keeps them, else built.
struct Kept<'k>(&'k dyn LegShapes);

impl Legs for Kept<'_> {
    fn leg(
        &self,
        planned: &PlannedStep<'_>,
        req: &LegReq,
        clock: &Clock,
    ) -> Result<Cow<'_, Leg>, Decline> {
        match self.0.kept(planned, req) {
            Some(shape) if shape.answers(req) => Ok(Cow::Borrowed(&shape.leg)),
            _ => planned
                .pool
                .leg_shape(req, planned.accounts, clock)
                .map(Cow::Owned),
        }
    }
}

/// **Whether a route builds, asked by a search**: the shape of the routes
/// it serves, on the pools its market holds, with what the request says
/// beside the ask (the fee, the tip, another recipient, the wrap, the
/// version, the deploy, the clock). The ask's mode, slippage and reserved
/// keys are its own. A route that does not build answers its decline's
/// label.
pub struct Buildability<'a, M> {
    pub market: &'a M,
    pub request: ShapeRequest<'a>,
    pub kept: &'a dyn LegShapes,
    /// The buffers of the thread that asks.
    pub scratch: &'a RefCell<BuildScratch>,
}

impl<M: Market> Buildable for Buildability<'_, M> {
    /// Every venue of the route with a live row in the deploy's config.
    fn joins(&self, pools: &[PoolId]) -> bool {
        let Ok(config) = SwapConfig::read(self.request.deploy) else {
            return false;
        };
        pools.iter().all(|id| {
            self.market.pool(*id).is_some_and(|pin| {
                let info = pin.held().pool.info();
                swap_ix::row_of(&config, &info.program, info.id).is_some()
            })
        })
    }

    fn shape(&self, routes: &[Route], ask: &Ask) -> Result<Shape, &'static str> {
        let req = ShapeRequest {
            mode: ask.mode,
            slippage_bps: ask.slippage_bps,
            reserve_keys: ask.reserve_keys,
            ..self.request
        };
        let mut pins = [const { None }; 2 * crate::MAX_STEPS];
        for (at, step) in routes
            .iter()
            .flat_map(|route| route.steps.iter())
            .enumerate()
        {
            let pin = self
                .market
                .pool(step.pool_id)
                .ok_or_else(|| Declined::PoolMissing(step.pool).label())?;
            if let Some(slot) = pins.get_mut(at) {
                *slot = Some(pin);
            }
        }
        let mut held = pins.iter().flatten().map(Pinned::held);
        Planned::with_routes(
            routes,
            || held.next().map(|h| (h.pool, h.accounts)),
            |planned| shape_with(planned, &req, self.kept, &mut self.scratch.borrow_mut()),
        )
        .map_err(|declined| declined.label())
    }
}
