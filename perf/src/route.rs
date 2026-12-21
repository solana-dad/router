//! **What a route on a module's pool costs as a transaction**, one step
//! on the pool of its recorded case each way, at the amounts its quotes
//! priced:
//!
//! - **its shape** (`shape.buy`, `shape.sell`), as a search asks it of a
//!   route it serves ([`dad_assembler::shape_with`], what the router's
//!   guard asks): the leg built for the made-up wallets, the thread's
//!   buffers kept between asks, as a serving thread keeps them;
//! - **its build** (`build.buy`, `build.sell`) for a wallet whose
//!   accounts the request says are there (`userAccounts`), version 1 with
//!   its bytes, the thread's buffers kept: a thread that built for the
//!   wallet before;
//! - **the build of the buy for a wallet the thread never built for**
//!   (`build.new-wallet`): a new wallet every call.
//!
//! The deploy's config has a row for the module, so a route goes through
//! the `swap` program as a router's does.
//!
//! A shape of a pool that is followed derives no address: what its leg
//! names of the pool is the pool's state's, and the made-up wallets'
//! accounts are the thread's, remembered (`dad_token::pda::Atas`). A
//! build for a wallet the thread built for derives none either, and one
//! for a new wallet derives each of the wallet's addresses once:
//! `tests/counts.rs` holds the numbers.

use std::cell::{Cell, RefCell};
use std::hint::black_box;
use std::rc::Rc;
use std::sync::Arc;

use dad_assembler::{
    build, shape_with, BuildScratch, Deploy, Fact, NoneKept, Planned, PlannedStep, Priority,
    Request, ShapeRequest, WalletFacts,
};
use dad_search::route::Step;
use dad_tx::wire::Version;
use dad_venue::{Accounts, Address, Clock, Mode, Pool, Venue};

use crate::chain::{Chain, TRADER};
use crate::ops::Op;

/// What a request with `userAccounts` says of every account it names:
/// it is there.
struct Said;

impl WalletFacts for Said {
    fn fact(&self, _account: &Address) -> Fact {
        Fact::Exists
    }
}

/// **The deploy of the `swap` program** whose config has a row for
/// `venue`, as its admin writes it from the module's own row.
fn deploy(venue: &dyn Venue) -> Deploy {
    let rows: Vec<_> = venue.row().of(venue.info()).into_iter().collect();
    let made = dad_testkit::deploy::Deploy::reference();
    Deploy {
        program: made.program,
        config: made.config,
        config_data: dad_testkit::deploy::config(&made.program, &rows, false),
        program_bytes: 80_040,
    }
}

/// The shape a search asks of a route it serves: exact in (exact out for
/// a buy whose program pins what it pays alone), 50 basis
/// points, version 1, native SOL wrapped, nothing else asked.
fn shape_request<'a>(deploy: &'a Deploy, clock: &'a Clock, mode: Mode) -> ShapeRequest<'a> {
    ShapeRequest {
        mode,
        slippage_bps: 50,
        fee: None,
        tip: false,
        another_recipient: false,
        wrap_sol: true,
        version: Version::V1,
        deploy,
        reserve_keys: 0,
        clock,
    }
}

/// The build of the route for `trader`, who pays and receives: its
/// accounts said to be there, a price a compute unit, version 1 and its
/// bytes.
fn request<'a>(deploy: &'a Deploy, clock: &'a Clock, trader: Address, mode: Mode) -> Request<'a> {
    Request {
        trader,
        recipient: trader,
        payer: trader,
        mode,
        slippage_bps: 50,
        min_profit: None,
        fee: None,
        tip: None,
        priority: Priority::PerUnit {
            micro_lamports: 10_000,
            most: 10_000_000,
        },
        wrap_sol: true,
        version: Version::V1,
        deploy,
        images: &[],
        blockhash: Some([0xB1; 32]),
        wallet: &Said,
        clock,
        rent: 6_960,
    }
}

/// The one-step route of `step` on `pool`.
fn planned<'a>(pool: &'a dyn Pool, accounts: &'a dyn Accounts, step: &'a Step) -> PlannedStep<'a> {
    PlannedStep {
        pool,
        accounts,
        step,
    }
}

/// A wallet nobody has, a new one at every `n`.
fn wallet(n: u64) -> Address {
    let mut bytes = [0x3c; 32];
    bytes[..8].copy_from_slice(&n.to_le_bytes());
    Address::new_from_array(bytes)
}

/// **Adds the route's operations of the module `name`**: its shape and
/// its build each way, and the buy's build for a new wallet. `sides` are
/// the two steps, the buy's first; each is shaped and built once here,
/// and a route that does not is said.
pub(crate) fn ops(
    ops: &mut Vec<Op>,
    name: &str,
    case: &str,
    chain: &Rc<Chain>,
    venue: &'static dyn Venue,
    pool: &Arc<dyn Pool>,
    sides: [(&'static str, Mode, Step); 2],
) -> Result<(), String> {
    for (side, mode, step) in sides {
        shaped_and_built(ops, name, (side, mode), case, chain, venue, pool, step)?;
    }
    Ok(())
}

/// **Adds the shape and the build of the one step `step` on `pool`**,
/// named `{name}.shape.{side}` and `{name}.build.{side}`, and for the
/// buy the build for a new wallet.
#[allow(clippy::too_many_arguments)]
pub(crate) fn shaped_and_built(
    ops: &mut Vec<Op>,
    name: &str,
    (side, mode): (&'static str, Mode),
    case: &str,
    chain: &Rc<Chain>,
    venue: &'static dyn Venue,
    pool: &Arc<dyn Pool>,
    step: Step,
) -> Result<(), String> {
    let deploy = Rc::new(deploy(venue));
    let clock = chain.clock();
    let mut scratch = BuildScratch::new();
    let steps = [planned(&**pool, &**chain, &step)];
    let route = [Planned {
        steps: &steps,
        share_bps: 10_000,
    }];
    let shape = shape_with(
        &route,
        &shape_request(&deploy, &clock, mode),
        &NoneKept,
        &mut scratch,
    )
    .map_err(|why| format!("{case}: the shape of the {side}: {why}"))?;
    let built = build(
        &route,
        &request(&deploy, &clock, TRADER, mode),
        &mut scratch,
    )
    .map_err(|why| format!("{case}: the build of the {side}: {why}"))?;
    {
        let (pool, deploy) = (Arc::clone(pool), Rc::clone(&deploy));
        let mut scratch = BuildScratch::new();
        ops.push(
            Op::new(
                format!("{name}.shape.{side}"),
                format!(
                    "{case}: one step through the swap program, {} keys, {} units, the \
                     thread's buffers kept",
                    shape.keys, shape.compute_units
                ),
                move |accounts| {
                    let steps = [planned(&*pool, accounts, &step)];
                    let route = [Planned {
                        steps: &steps,
                        share_bps: 10_000,
                    }];
                    let req = shape_request(&deploy, &clock, mode);
                    black_box(shape_with(&route, &req, &NoneKept, &mut scratch).ok());
                },
            )
            .on(chain),
        );
    }
    {
        let (pool, deploy) = (Arc::clone(pool), Rc::clone(&deploy));
        let mut scratch = BuildScratch::new();
        ops.push(
            Op::new(
                format!("{name}.build.{side}"),
                format!(
                    "{case}: for a wallet the thread built for, its accounts said, version \
                     1 and its {} bytes",
                    built.transaction.as_ref().map_or(0, Vec::len)
                ),
                move |accounts| {
                    let steps = [planned(&*pool, accounts, &step)];
                    let route = [Planned {
                        steps: &steps,
                        share_bps: 10_000,
                    }];
                    let req = request(&deploy, &clock, TRADER, mode);
                    black_box(build(&route, &req, &mut scratch).ok());
                },
            )
            .on(chain),
        );
    }
    if side != "buy" {
        return Ok(());
    }
    let (pool, deploy) = (Arc::clone(pool), Rc::clone(&deploy));
    let scratch = Rc::new(RefCell::new(BuildScratch::new()));
    let made = Rc::new(Cell::new(0u64));
    ops.push(
        Op::fresh(
            format!("{name}.build.new-wallet"),
            format!("{case}: the buy for a wallet the thread never built for"),
            move |_| {
                made.set(made.get() + 1);
                let (pool, deploy, scratch) =
                    (Arc::clone(&pool), Rc::clone(&deploy), Rc::clone(&scratch));
                let trader = wallet(made.get());
                Box::new(move |accounts: &dyn Accounts| {
                    let steps = [planned(&*pool, accounts, &step)];
                    let route = [Planned {
                        steps: &steps,
                        share_bps: 10_000,
                    }];
                    let req = request(&deploy, &clock, trader, mode);
                    black_box(build(&route, &req, &mut scratch.borrow_mut()).ok());
                })
            },
        )
        .on(chain),
    );
    Ok(())
}
