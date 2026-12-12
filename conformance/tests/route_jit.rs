//! **`JIT` routing on the real programs** (SPEC §4.6.1).
//!
//! Four public venues have a recorded pool of SOL and USDC that the
//! program's kernels price: Raydium CPMM and Raydium AMM v4 (kernel 1, a
//! constant product), Orca Whirlpool and Raydium CLMM (kernel 3, a turn of
//! concentrated liquidity inside the range the quote held). They are put
//! on one bench with the `swap` program built from this source, a split of
//! them is built as the router builds it and folded into one `JIT` group
//! ([`dad_assembler::jit::fold`]), and the group is run:
//!
//! - **each candidate pays what its module quotes**: the program gives
//!   each candidate the share the kernels give it on the state it reads,
//!   and what each candidate's venue takes and pays, in the program's
//!   event, is that share and its module's quote of it, to the atom; the
//!   kernel's quote of each share is the module's;
//! - **a pool moved between the quote and the landing is left for the
//!   other**: after another swap moves the better pool, the fixed route
//!   on it is refused at its minimum, and the group lands on another pool
//!   at that pool's quote;
//! - **compute**: the program's own burn, the kernels' pricing of every
//!   candidate in it, is within what the build declares for the
//!   instruction, and the transaction within its limit.

use std::sync::Arc;

use dad_assembler::jit::fold;
use dad_assembler::{Built, Deploy};
use dad_conformance::bench::Bench;
use dad_conformance::route::{
    chain, declared_envelope, land, own_burn, step, Ask, Market, RouteOf,
};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{Address, Instruction, JitReads, Mode, Pool, Venue};
use dad_wire::budget::CU_MODEL;
use dad_wire::event::{EventView, StepRecord};
use dad_wire::jit::{self, Cand};

// Orca's case first: the bench runs at the first case's clock, and Orca's
// pool refuses a clock behind its last write (its case is the latest).
const ORCA: usize = 0;
const CPMM: usize = 1;
const V4: usize = 2;
const CLMM: usize = 3;
const DLMM: usize = 4;

fn venues() -> [(&'static dyn Venue, &'static str); 5] {
    [
        (&dad_venue_orca_whirlpool::MODULE, "orca-whirlpool-sol-usdc"),
        (&dad_venue_raydium_cpmm::MODULE, "raydium-cpmm-sol-usdc"),
        (&dad_venue_raydium_v4::MODULE, "raydium-v4-sol-usdc"),
        (&dad_venue_raydium_clmm::MODULE, "raydium-clmm-sol-usdc"),
        (&dad_venue_meteora_dlmm::MODULE, "meteora-dlmm-sol-usdc"),
    ]
}

struct Scene {
    market: Market,
    deploy: Deploy,
    pools: Vec<Arc<dyn Pool>>,
    usdc: Address,
}

fn scene() -> Scene {
    let cases: Vec<&str> = venues().iter().map(|(_, c)| *c).collect();
    let mods: Vec<&dyn Venue> = venues().iter().map(|(v, _)| *v).collect();
    let mut market = Market::of(&cases);
    let deploy = market.deploy(&mods);
    let pools: Vec<Arc<dyn Pool>> = mods.iter().map(|v| market.pool(*v)).collect();
    let usdc = pools[CPMM].pair().other(&WRAPPED_SOL_MINT).unwrap().mint;
    for p in &pools {
        assert_eq!(p.pair().other(&WRAPPED_SOL_MINT).unwrap().mint, usdc);
    }
    let trader = market.bench.trader;
    let token_program = pools[0]
        .pair()
        .other(&WRAPPED_SOL_MINT)
        .unwrap()
        .token_program;
    market
        .bench
        .fund(&trader, &usdc, &token_program, 1_000_000_000_000)
        .unwrap();
    Scene {
        market,
        deploy,
        pools,
        usdc,
    }
}

/// Where the program reads pool `p` for a swap that gives `input`.
fn reads(s: &Scene, p: usize, input: &Address) -> JitReads {
    let pool = &s.pools[p];
    pool.jit(input, &s.market.bench.chain(), &s.market.bench.clock())
        .unwrap_or_else(|| panic!("{} has no JIT reads", pool.info().name))
}

fn u_at(bench: &Bench, key: &Address, off: u16, len: usize) -> u128 {
    let data = bench.account(key).unwrap().data;
    let off = usize::from(off);
    let mut b = [0u8; 16];
    b[..len].copy_from_slice(&data[off..off + len]);
    u128::from_le_bytes(b)
}

/// **A candidate as the program prices it** off `bench` now: what it pays
/// for an amount, 0 where it serves none.
/// A DLMM pair now: its state, its arrays' indexes and bytes, the most bins.
type BinsHeld = (dad_num::bins::Pair, Vec<(i32, Vec<u8>)>, u8);

struct Priced {
    /// Kernel 4: the pair now, its arrays' indexes and bytes, the most bins.
    bins: Option<BinsHeld>,
    /// Kernel 3's walk form: the ticks it may cross, read now.
    crosses: Vec<dad_num::cl::Cross>,
    position: Option<dad_num::cl::Position>,
    cp: Option<Cand>,
    cl: Option<(u128, u128, u32, u32, bool, u128, u128)>,
    curve: Option<jit::Curve>,
}

impl Priced {
    fn of(bench: &Bench, r: &JitReads) -> Priced {
        if let Some(b) = &r.bins {
            let data = |k: &Address| match dad_venue::Accounts::get(&bench.chain(), k) {
                dad_venue::Held::Present(a) => a.data.to_vec(),
                _ => Vec::new(),
            };
            let pair = data(&b.active.account);
            let at = |off: usize, len: usize| &pair[off..off + len];
            let u16_ = |o| u16::from_le_bytes(at(o, 2).try_into().unwrap());
            let u32_ = |o| u32::from_le_bytes(at(o, 4).try_into().unwrap());
            let active_id = i32::from_le_bytes(at(76, 4).try_into().unwrap());
            let fee = dad_num::bins::FeeParameters {
                base_factor: u16_(8),
                filter_period: u16_(10),
                decay_period: u16_(12),
                reduction_factor: u16_(14),
                variable_fee_control: u32_(16),
                max_volatility_accumulator: u32_(20),
                base_fee_power_factor: pair[34],
                volatility_accumulator: u32_(40),
                volatility_reference: u32_(44),
                index_reference: i32::from_le_bytes(at(48, 4).try_into().unwrap()),
                last_update_timestamp: i64::from_le_bytes(at(56, 8).try_into().unwrap()),
            };
            let fees =
                dad_num::bins::Fees::at(&fee, u16_(80), active_id, bench.clock().unix_timestamp)
                    .unwrap();
            let arrays = b
                .arrays
                .iter()
                .map(|k| {
                    let d = data(k);
                    (i64::from_le_bytes(d[8..16].try_into().unwrap()) as i32, d)
                })
                .collect();
            return Priced {
                bins: Some((
                    dad_num::bins::Pair {
                        active_id,
                        swap_for_y: b.swap_for_y,
                        fee_on_input: b.fee_on_input,
                        orders: b.orders,
                        fees,
                    },
                    arrays,
                    b.most_bins,
                )),
                crosses: Vec::new(),
                position: None,
                cp: None,
                cl: None,
                curve: None,
            };
        }
        let sum = |terms: &[dad_venue::JitRead]| -> i128 {
            terms
                .iter()
                .map(|t| {
                    let v = if t.signed {
                        u_at(bench, &t.account, t.off, 8) as u64 as i64 as i128
                    } else {
                        u_at(bench, &t.account, t.off, 8) as i128
                    };
                    if t.neg {
                        -v
                    } else {
                        v
                    }
                })
                .sum()
        };
        if let Some(c) = &r.curve {
            let cap = |terms: &[dad_venue::JitRead]| {
                if terms.is_empty() {
                    jit::NO_CAP
                } else {
                    u64::try_from(sum(terms)).unwrap()
                }
            };
            return Priced {
                bins: None,
                crosses: Vec::new(),
                position: None,
                cp: None,
                cl: None,
                curve: Some(jit::Curve {
                    x: u64::try_from(sum(&c.input)).unwrap(),
                    y: u64::try_from(sum(&c.output)).unwrap(),
                    in_cap: cap(&c.in_cap),
                    out_cap: cap(&c.out_cap),
                    mode: c.mode,
                    rates: c.rates,
                    rate_ppm: c.rate_ppm,
                }),
            };
        }
        if let Some(cl) = r.cl.as_ref().filter(|cl| cl.tracked_out.is_some()) {
            let tracked = cl.tracked_out.as_ref().unwrap();
            return Priced {
                bins: None,
                crosses: Vec::new(),
                position: Some(dad_num::cl::Position {
                    sqrt_price: u_at(bench, &cl.sqrt_price.account, cl.sqrt_price.off, 16),
                    liquidity: u_at(bench, &cl.liquidity.account, cl.liquidity.off, 16),
                    fee_numerator: u64::from(r.fee_in_ppm.max(r.fee_out_ppm)),
                    fee_on_input: r.fee_out_ppm == 0,
                    a_to_b: cl.a_to_b,
                    min: cl.lower,
                    max: cl.upper,
                    tracked_out: u_at(bench, &tracked.account, tracked.off, 8) as u64,
                }),
                cp: None,
                cl: None,
                curve: None,
            };
        }
        if let Some(cl) = &r.cl {
            return Priced {
                bins: None,
                crosses: cl
                    .crossings
                    .iter()
                    .map(|x| dad_num::cl::Cross {
                        net: u_at(bench, &x.net.account, x.net.off, 16) as i128,
                        lower: x.lower,
                        upper: x.upper,
                    })
                    .collect(),
                position: None,
                cp: None,
                curve: None,
                cl: Some((
                    u_at(bench, &cl.sqrt_price.account, cl.sqrt_price.off, 16),
                    u_at(bench, &cl.liquidity.account, cl.liquidity.off, 16),
                    r.fee_in_ppm,
                    r.fee_out_ppm,
                    cl.a_to_b,
                    cl.lower,
                    cl.upper,
                )),
            };
        }
        let side = |terms: &[dad_venue::JitRead]| -> u64 {
            let mut sum: i128 = 0;
            for t in terms {
                let v = u_at(bench, &t.account, t.off, 8) as i128;
                sum += if t.neg { -v } else { v };
            }
            u64::try_from(sum).unwrap()
        };
        Priced {
            bins: None,
            crosses: Vec::new(),
            position: None,
            cp: Some(Cand {
                x: side(&r.input),
                y: side(&r.output),
                fee_in_ppm: r.fee_in_ppm,
                fee_out_ppm: r.fee_out_ppm,
            }),
            cl: None,
            curve: None,
        }
    }

    fn quote(&self, a: u64) -> u64 {
        if let Some((pair, arrays, most)) = &self.bins {
            return dad_num::bins::exact_in(
                pair,
                arrays.len(),
                |k| Some(arrays.get(k)?.0),
                |k, place| dad_num::bins::Bin::read(&arrays.get(k)?.1, place),
                a,
                u32::from(*most),
            )
            .unwrap_or(0);
        }
        if let Some(p) = &self.position {
            return dad_num::cl::position_exact_in(p, a).unwrap_or(0);
        }
        if let Some(c) = &self.curve {
            return jit::curve_quote(c, a);
        }
        match (&self.cp, &self.cl) {
            (Some(c), _) => jit::quote(c, a),
            (None, Some(k)) => {
                let (sqrt, l, fin, fout, a_to_b, lower, upper) = *k;
                let turn = dad_num::cl::Turn {
                    sqrt_price: sqrt,
                    liquidity: l,
                    fee_in: fin,
                    fee_out: fout,
                    a_to_b,
                    lower,
                    upper,
                };
                dad_num::cl::walk_exact_in(&turn, &self.crosses, a).unwrap_or(0)
            }
            _ => 0,
        }
    }
}

/// What the program shares `amount` into among `group` on `bench` now.
fn shares(s: &Scene, group: &[usize], input: &Address, amount: u64, max_legs: u8) -> Vec<u64> {
    let all: Vec<JitReads> = group.iter().map(|&p| reads(s, p, input)).collect();
    shares_with(s, &all, amount, max_legs)
}

/// The same with the reads a group was built with (its ranges the
/// quote's), on the state the bench holds now.
fn shares_with(s: &Scene, all: &[JitReads], amount: u64, max_legs: u8) -> Vec<u64> {
    let group = all;
    let priced: Vec<Priced> = all.iter().map(|r| Priced::of(&s.market.bench, r)).collect();
    let mut out = vec![0u64; group.len()];
    let all_cp = priced.iter().all(|p| p.cp.is_some());
    let total = if all_cp {
        let cands: Vec<Cand> = priced.iter().map(|p| p.cp.unwrap()).collect();
        jit::split(amount, &cands, max_legs, &mut out)
    } else {
        jit::split_fine(
            amount,
            group.len(),
            max_legs,
            |i, a| priced[i].quote(a),
            &mut out,
        )
    };
    assert!(total > 0, "no candidate of {group:?} serves {amount}");
    out
}

/// The split of `amount` of `input`, an equal share on each pool of
/// `group`, as the router builds it, and the same folded into one group,
/// at `floor` where one is given.
fn built(
    s: &Scene,
    group: &[usize],
    input: Address,
    amount: u64,
    slippage_bps: u32,
    max_legs: u8,
    floor: Option<u64>,
) -> (Built, Built) {
    let bench = &s.market.bench;
    let n = group.len() as u64;
    let routes: Vec<[(&dyn Pool, dad_search::route::Step); 1]> = group
        .iter()
        .enumerate()
        .map(|(k, &p)| {
            let pool: &dyn Pool = &*s.pools[p];
            let part = if k as u64 == n - 1 {
                amount - amount / n * (n - 1)
            } else {
                amount / n
            };
            [(pool, chain(bench, &[pool], input, part)[0])]
        })
        .collect();
    let each = (10_000 / n) as u16;
    let shares: Vec<RouteOf<'_>> = routes
        .iter()
        .enumerate()
        .map(|(k, r)| {
            (
                &r[..],
                if k as u64 == n - 1 {
                    10_000 - each * (n as u16 - 1)
                } else {
                    each
                },
            )
        })
        .collect();
    let ask = Ask {
        slippage_bps,
        ..Ask::EXACT_IN
    };
    let split = s
        .market
        .build(&s.deploy, &shares, &ask, &bench.chain())
        .unwrap_or_else(|why| panic!("the split of {group:?}: {why}"));
    let all: Vec<JitReads> = group.iter().map(|&p| reads(s, p, &input)).collect();
    let folded = fold(&split, &all, max_legs, floor).unwrap();
    (split, folded)
}

/// The route on pool `p` alone, built as the router builds it.
fn alone(s: &Scene, p: usize, input: Address, amount: u64, slippage_bps: u32) -> Built {
    let bench = &s.market.bench;
    let pool: &dyn Pool = &*s.pools[p];
    let one = [(pool, chain(bench, &[pool], input, amount)[0])];
    let ask = Ask {
        slippage_bps,
        ..Ask::EXACT_IN
    };
    s.market
        .build(&s.deploy, &[(&one, 10_000)], &ask, &bench.chain())
        .unwrap()
}

/// The `swap` program's event in `logs`: each step's record.
fn event(logs: &[String]) -> Vec<StepRecord> {
    let mut found = None;
    for line in logs {
        if let Some(fields) = line.strip_prefix("Program data: ") {
            for f in fields.split(' ') {
                let bytes = dad_conformance::rpc::unbase64(f).unwrap();
                if let Some(v) = EventView::parse(&bytes) {
                    found = Some(v.steps().collect::<Vec<_>>());
                }
            }
        }
    }
    found.expect("the swap program's event")
}

fn module_quote(bench: &Bench, pool: &dyn Pool, input: Address, amount: u64) -> u64 {
    step(bench, pool, input, amount, Mode::ExactIn).amount_out
}

/// Lands the group folded of `group` and holds each candidate to its
/// share and its module's quote of it; returns the event and the
/// program's own burn.
fn lands_at_its_quotes(
    s: &Scene,
    group: &[usize],
    input: Address,
    amount: u64,
    max_legs: u8,
    what: &str,
) -> (Vec<StepRecord>, u64) {
    let (_, folded) = built(s, group, input, amount, 50, max_legs, None);
    let want = shares(s, group, &input, amount, max_legs);
    let priced: Vec<Priced> = group
        .iter()
        .map(|&p| Priced::of(&s.market.bench, &reads(s, p, &input)))
        .collect();
    let ran = land(&s.market, &folded, &folded.instructions)
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let steps = event(&ran.outcome.logs);
    assert_eq!(steps.len(), group.len(), "{what}");
    let mut paid = 0u64;
    for (k, rec) in steps.iter().enumerate() {
        let pool = &*s.pools[group[k]];
        assert_eq!(
            rec.actual_in,
            want[k],
            "{what}: {} takes its share",
            pool.info().name
        );
        let quoted = if want[k] == 0 {
            0
        } else {
            module_quote(&s.market.bench, pool, input, want[k])
        };
        assert_eq!(
            rec.actual_out,
            quoted,
            "{what}: {} pays its module's quote",
            pool.info().name
        );
        if want[k] > 0 {
            assert_eq!(
                priced[k].quote(want[k]),
                quoted,
                "{what}: {} kernel",
                pool.info().name
            );
        }
        paid += rec.actual_out;
    }
    if input == WRAPPED_SOL_MINT {
        let usdc_account = dad_token::pda::ata(
            &s.market.bench.trader,
            &s.pools[CPMM].pair().other(&input).unwrap().token_program,
            &s.usdc,
        )
        .unwrap();
        assert_eq!(
            ran.outcome.token_delta(&usdc_account),
            i128::from(paid),
            "{what}"
        );
    }
    // What the router prices the group at, as the bench's accounts stand,
    // is what the program paid.
    assert_eq!(
        router_priced(s, &folded),
        Some(paid),
        "{what}: the router's price"
    );
    let program = folded.instructions[usize::from(folded.swaps[0])].program_id;
    let own = own_burn(&ran.outcome.logs, &program, 0).unwrap();
    let declared = declared_envelope(&s.market.bench, &folded, 0);
    assert!(
        own <= declared,
        "{what}: the program burnt {own}, declared {declared}"
    );
    assert!(
        ran.outcome.compute_units <= u64::from(folded.compute_units),
        "{what}"
    );
    println!(
        "{what}: shares {want:?}, paid {:?}, program own {own} of {declared} declared, \
         transaction {} of {}",
        steps.iter().map(|r| r.actual_out).collect::<Vec<_>>(),
        ran.outcome.compute_units,
        folded.compute_units
    );
    (steps, own)
}

/// [`dad_assembler::jit::priced`] on the bench's accounts: what the
/// router prices a folded group at before it sends it.
fn router_priced(s: &Scene, folded: &Built) -> Option<u64> {
    let chain = s.market.bench.chain();
    let data = |key: &Address| match dad_venue::Accounts::get(&chain, key) {
        dad_venue::Held::Present(account) => Some(account.data),
        _ => None,
    };
    dad_assembler::jit::priced(
        folded,
        &data,
        dad_assembler::jit::Sharing::Sixteenths,
        s.market.bench.clock().unix_timestamp,
    )
}

/// The amounts a group is run at: a ten-thousandth, a thousandth and a
/// hundredth of the shallowest constant product's input reserve, and for
/// the concentrated pools a quarter and a half of the least one turn
/// holds.
fn ladder(s: &Scene, input: &Address) -> Vec<u64> {
    let x = [CPMM, V4]
        .iter()
        .map(|&p| {
            Priced::of(&s.market.bench, &reads(s, p, input))
                .cp
                .unwrap()
                .x
        })
        .min()
        .unwrap();
    vec![x / 10_000, x / 1_000, x / 100, x / 10]
}

#[test]
fn each_candidate_pays_what_its_module_quotes() {
    let s = scene();
    let mut split_seen = false;
    let mut cl_called = [false; 4];
    for input in [WRAPPED_SOL_MINT, s.usdc] {
        for amount in ladder(&s, &input) {
            for group in [vec![CPMM, V4], vec![ORCA, CLMM], vec![CPMM, V4, ORCA, CLMM]] {
                for max_legs in [1, 2] {
                    let served = shares(&s, &group, &input, amount, max_legs);
                    let what = format!("{amount} of {input}, {group:?}, at most {max_legs}");
                    let (steps, _) =
                        lands_at_its_quotes(&s, &group, input, amount, max_legs, &what);
                    let called = steps.iter().filter(|r| r.actual_in > 0).count();
                    assert!(called >= 1 && called <= usize::from(max_legs), "{what}");
                    split_seen |= called == 2;
                    for (k, &p) in group.iter().enumerate() {
                        cl_called[p] |= served[k] > 0;
                    }
                }
            }
        }
    }
    assert!(split_seen, "an order is shared between two pools");
    assert!(
        cl_called[ORCA] && cl_called[CLMM],
        "both concentrated pools are called: {cl_called:?}"
    );
}

#[test]
fn a_pool_moved_between_quote_and_landing_is_left_for_the_other() {
    // In the pools' own order: a candidate's place is its pool's number.
    let group = [ORCA, CPMM, V4, CLMM];
    let mut s = scene();
    let input = WRAPPED_SOL_MINT;
    let amount = ladder(&s, &input)[0];
    // At the quote, the best of the four takes the whole order.
    let quote_reads: Vec<JitReads> = group.iter().map(|&p| reads(&s, p, &input)).collect();
    let at_quote = shares_with(&s, &quote_reads, amount, 1);
    let best = group[at_quote.iter().position(|&a| a > 0).unwrap()];
    let quoted: Vec<u64> = group
        .iter()
        .map(|&p| module_quote(&s.market.bench, &*s.pools[p], input, amount))
        .collect();
    let q_best = quoted[best];
    let next = *quoted.iter().filter(|&&q| q < q_best).max().unwrap();
    let gap_bp = (q_best - next) * 10_000 / q_best;
    let slippage = u32::try_from(gap_bp + 5).unwrap();
    let fixed = alone(&s, best, input, amount, slippage);
    let (_, picked) = built(
        &s,
        &group,
        input,
        amount,
        slippage,
        1,
        Some(fixed.min_return),
    );
    let (_, shared) = built(
        &s,
        &group,
        input,
        amount,
        slippage,
        2,
        Some(fixed.min_return),
    );
    // Other wallets trade on the best pool, past the slippage: a constant
    // product by their swaps; a concentrated pool, whose recorded tick
    // arrays hold no swap that far, by the price such swaps leave it at,
    // written into its account with its tick (its liquidity as it was).
    let mut pushed = 0u64;
    if best == ORCA || best == CLMM {
        let (sqrt_at, tick_at) = if best == ORCA { (65, 81) } else { (253, 269) };
        let key = s.pools[best].key();
        let mut account = s.market.bench.account(&key).unwrap();
        let sqrt = u128::from_le_bytes(account.data[sqrt_at..sqrt_at + 16].try_into().unwrap());
        let a_to_b = reads(&s, best, &input).cl.unwrap().a_to_b;
        // Against the trader: down where token A goes in, up otherwise.
        let mut step_bp = gap_bp + u64::from(slippage) + 20;
        loop {
            let f = (step_bp as f64 / 2.0) / 10_000.0;
            let moved = if a_to_b {
                (sqrt as f64 * (1.0 - f)) as u128
            } else {
                (sqrt as f64 * (1.0 + f)) as u128
            };
            let p = (moved as f64 / 18_446_744_073_709_551_616.0).powi(2);
            let tick = (p.ln() / 1.0001f64.ln()).floor() as i32;
            account.data[sqrt_at..sqrt_at + 16].copy_from_slice(&moved.to_le_bytes());
            account.data[tick_at..tick_at + 4].copy_from_slice(&tick.to_le_bytes());
            s.market
                .bench
                .svm
                .set_account(key, account.clone())
                .unwrap();
            // The module opens the pool again from what it holds now.
            let fresh = s.market.pool(venues()[best].0);
            if module_quote(&s.market.bench, &*fresh, input, amount) < fixed.min_return {
                break;
            }
            step_bp *= 2;
            assert!(step_bp < 5_000, "the best pool does not move");
        }
    } else {
        let mut push = amount * 8;
        let mut tries = 0;
        while module_quote(&s.market.bench, &*s.pools[best], input, amount) >= fixed.min_return {
            let bench = &s.market.bench;
            let pool: &dyn Pool = &*s.pools[best];
            let one = [(pool, chain(bench, &[pool], input, push)[0])];
            let ask = Ask {
                slippage_bps: 100,
                ..Ask::EXACT_IN
            };
            let moving = s
                .market
                .build(&s.deploy, &[(&one, 10_000)], &ask, &bench.chain())
                .ok();
            match moving.map(|m| s.market.bench.send(&m.instructions)) {
                Some(Ok(_)) => {
                    pushed += push;
                    push *= 2;
                }
                // Past what one transaction computes: smaller swaps.
                _ => push = (push / 2).max(amount),
            }
            tries += 1;
            assert!(tries < 200, "the best pool does not move");
        }
    }
    let push = pushed;
    s.pools = venues().iter().map(|(v, _)| s.market.pool(*v)).collect();
    let after = shares_with(&s, &quote_reads, amount, 1);
    let now: Vec<u64> = group
        .iter()
        .map(|&p| module_quote(&s.market.bench, &*s.pools[p], input, amount))
        .collect();
    let chosen = group[after.iter().position(|&a| a > 0).unwrap()];
    assert_ne!(chosen, best, "another pool is the better one now");
    assert!(
        now[best] < fixed.min_return && now[chosen] >= fixed.min_return,
        "best {best} chosen {chosen}: quoted {quoted:?}, now {now:?}, shares {after:?}, floor {}",
        fixed.min_return
    );
    let why = match land(&s.market, &fixed, &fixed.instructions) {
        Ok(_) => panic!("the fixed route on the moved pool lands"),
        Err(why) => why,
    };
    assert!(why.contains(", Custom("), "{why}");
    let ran = land(&s.market, &picked, &picked.instructions).unwrap();
    let steps = event(&ran.outcome.logs);
    assert_eq!(steps[best].actual_in, 0, "the moved pool is not called");
    assert_eq!(steps[chosen].actual_in, amount);
    assert_eq!(steps[chosen].actual_out, now[chosen]);
    let ran2 = land(&s.market, &shared, &shared.instructions).unwrap();
    let paid2: u64 = event(&ran2.outcome.logs).iter().map(|r| r.actual_out).sum();
    assert!(paid2 >= now[chosen]);
    println!(
        "moved: {} was {gap_bp} bp ahead of the next at the quote, slippage {slippage} bp; after \
         it moved ({push} swapped on it, or its price written) the fixed route is refused ({why}); \
         the group paid {} on {} where {} would pay {} (floor {}); two legs paid {paid2}",
        s.pools[best].info().name,
        now[chosen],
        s.pools[chosen].info().name,
        s.pools[best].info().name,
        now[best],
        fixed.min_return
    );
}

#[test]
fn the_kernels_compute_is_within_what_is_declared() {
    let s = scene();
    let input = WRAPPED_SOL_MINT;
    let amount = ladder(&s, &input)[0];
    for (group, per_candidate) in [
        (vec![CPMM, V4], CU_MODEL.pred_jit),
        (vec![ORCA, CLMM], CU_MODEL.pred_jit_cl),
    ] {
        let picked = shares(&s, &group, &input, amount, 1);
        let best = group[picked.iter().position(|&a| a > 0).unwrap()];
        let fixed = alone(&s, best, input, amount, 50);
        let ran = land(&s.market, &fixed, &fixed.instructions).unwrap();
        let program = fixed.instructions[usize::from(fixed.swaps[0])].program_id;
        let fixed_own = own_burn(&ran.outcome.logs, &program, 0).unwrap();
        let what = format!("compute {group:?}");
        let (_, group_own) = lands_at_its_quotes(&s, &group, input, amount, 1, &what);
        let per = group_own.saturating_sub(fixed_own) / group.len() as u64;
        println!(
            "{what}: the program's own burn, fixed {fixed_own}, group {group_own}: {per} a \
             candidate, declared {per_candidate}"
        );
        assert!(per <= per_candidate, "{what}: a candidate costs {per}");
    }
}

/// **A pool as a group of one**, each way, on its venue's own program: the
/// program prices it before it runs, the venue takes the whole input and
/// pays what its route pays unfolded (its module's quote, less the rent a
/// native-SOL leg declares), and the kernel's quote is the module's. Run at
/// amounts both the kernel and the module quote: a sale of a curve's coin
/// within what the curve sold. Returns the directions proved.
fn group_of_one_pays(venue: &'static dyn Venue, case: &str) -> Vec<String> {
    let mut market = Market::of(&[case]);
    let deploy = market.deploy(&[venue]);
    let pool = market.pool(venue);
    let pair = pool.pair();
    let trader = market.bench.trader;
    for side in [pair.base, pair.quote] {
        if side.mint != WRAPPED_SOL_MINT {
            market
                .bench
                .fund(&trader, &side.mint, &side.token_program, u64::MAX / 4)
                .unwrap();
        }
    }
    let s = Scene {
        market,
        deploy,
        pools: vec![pool.clone()],
        usdc: pair.quote.mint,
    };
    let mut proved = Vec::new();
    for input in [pair.base.mint, pair.quote.mint] {
        let Some(r) = pool.jit(&input, &s.market.bench.chain(), &s.market.bench.clock()) else {
            println!("{case} {input}: no candidate");
            continue;
        };
        let priced = Priced::of(&s.market.bench, &r);
        // What the candidate holds of its input: a curve's reserve, its cap.
        let depth = match (&priced.curve, &priced.cp, &priced.cl) {
            (Some(c), _, _) => c.x.min(c.in_cap),
            (_, Some(c), _) => c.x,
            _ => {
                // A position: what the pool tracks of the input (680 for
                // token a, 688 for token b, the other of the output's).
                let cl = r.cl.as_ref().unwrap();
                let out = cl.tracked_out.as_ref().unwrap();
                let input_at = if out.off == 688 { 680 } else { 688 };
                u_at(&s.market.bench, &out.account, input_at, 8) as u64
            }
        };
        let mut landed = 0;
        for base in [depth / 10_000, depth / 1_000, depth / 100] {
            // The first amount from `base` on that both quote.
            let found = (base.max(1)..base.max(1) + 20_000).find_map(|amount| {
                let q = pool
                    .quote(&dad_venue::Query {
                        accounts: &s.market.bench.chain(),
                        clock: &s.market.bench.clock(),
                        input,
                        amount,
                        mode: Mode::ExactIn,
                        walk: dad_venue::Walk::WIDEST,
                    })
                    .ok()?;
                (priced.quote(amount) > 0).then_some((amount, q.amount))
            });
            let Some((amount, quoted)) = found else {
                println!("{case} {input}: nothing both quote from {base}");
                continue;
            };
            let what = format!("{case}: {amount} of {input}");
            assert_eq!(
                priced.quote(amount),
                quoted,
                "{what}: the kernel quotes as the module"
            );
            let (route, folded) = built(&s, &[0], input, amount, 50, 1, None);
            // The router prices the group as the kernel does.
            assert_eq!(
                router_priced(&s, &folded),
                Some(priced.quote(amount)),
                "{what}: the router's price"
            );
            let fixed = land(&s.market, &route, &route.instructions)
                .unwrap_or_else(|why| panic!("{what}: unfolded: {why}"));
            let unfolded = event(&fixed.outcome.logs)[0];
            let measured = unfolded.actual_out;
            let ran = land(&s.market, &folded, &folded.instructions)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let steps = event(&ran.outcome.logs);
            // A native-SOL input moves the rent its leg declares too.
            assert_eq!(
                steps[0].actual_in, unfolded.actual_in,
                "{what}: takes what its route takes"
            );
            assert_eq!(
                steps[0].actual_out, measured,
                "{what}: pays what its route pays"
            );
            let native_out = pool.pair().other(&input).is_some_and(|o| o.native);
            if !native_out {
                assert_eq!(
                    steps[0].actual_out, quoted,
                    "{what}: pays its module's quote"
                );
            }
            let program = folded.instructions[usize::from(folded.swaps[0])].program_id;
            let own = own_burn(&ran.outcome.logs, &program, 0).unwrap();
            let declared = declared_envelope(&s.market.bench, &folded, 0);
            assert!(
                own <= declared,
                "{what}: the program burnt {own}, declared {declared}"
            );
            println!(
                "{what}: paid {}, program own {own} of {declared}",
                steps[0].actual_out
            );
            landed += 1;
        }
        if landed > 0 {
            proved.push(format!("{case} {input}"));
        }
    }
    proved
}

/// **Kernel 2 and kernel 3's position form, each way, as groups of one**:
/// PumpSwap, Pump.fun, LaunchLab and Meteora DAMM v2 (its fee on either
/// side, a high fee). Every direction the module makes a candidate of is
/// proved, none skipped.
#[test]
fn every_curve_and_position_pays_what_its_module_quotes_each_way() {
    let mut proved = Vec::new();
    // The ways each case can trade: a curve that has sold nothing yet
    // (`raydium-launchlab-sol`) buys only, for the module as for the program;
    // a Pump.fun curve sells only (its buy is no candidate, `Curve::jit`).
    for (venue, case, ways) in [
        (
            &dad_venue_pumpswap::MODULE as &'static dyn Venue,
            "pumpswap-sol",
            2,
        ),
        (&dad_venue_pumpfun::MODULE, "pumpfun-sol", 1),
        (
            &dad_venue_raydium_launchlab::MODULE,
            "raydium-launchlab-sol",
            1,
        ),
        (
            &dad_venue_raydium_launchlab::MODULE,
            "raydium-launchlab-creator-fee",
            2,
        ),
        (
            &dad_venue_meteora_damm_v2::MODULE,
            "meteora-damm-v2-both-token",
            2,
        ),
        (
            &dad_venue_meteora_damm_v2::MODULE,
            "meteora-damm-v2-only-b",
            2,
        ),
        (
            &dad_venue_meteora_damm_v2::MODULE,
            "meteora-damm-v2-high-fee",
            2,
        ),
    ] {
        let got = group_of_one_pays(venue, case);
        println!("{case}: proved {got:?}");
        assert_eq!(got.len(), ways, "{case}: every way is proved: {got:?}");
        proved.extend(got);
    }
    assert_eq!(proved.len(), 12);
}

/// **What no turn of either concentrated pool serves alone, the two
/// serve together**: an input past one turn of each, under one turn of
/// both (the walk across ticks aside, which serves more). The coarse sharing (the best alone, or the best two at quarters)
/// prices it at nothing; by sixteenths the program shares it between the
/// two, each within its turn, and each pays its module's quote. The
/// router's price is what the program paid.
#[test]
fn what_each_pool_crosses_a_tick_for_the_two_serve_together() {
    let s = scene();
    let input = WRAPPED_SOL_MINT;
    let group = [ORCA, CLMM];
    let priced: Vec<Priced> = group
        .iter()
        .map(|&p| Priced::of(&s.market.bench, &reads(&s, p, &input)))
        .collect();
    // The most each serves in one turn.
    let start = ladder(&s, &input)[0];
    // One turn each: the walk across ticks set aside.
    let priced: Vec<Priced> = priced
        .into_iter()
        .map(|p| Priced {
            bins: None,
            crosses: Vec::new(),
            ..p
        })
        .collect();
    let turn = |p: &Priced| -> u64 {
        assert!(p.quote(start) > 0, "{start} serves");
        let (mut ok, mut over) = (start, start * 2);
        while p.quote(over) > 0 {
            ok = over;
            over *= 2;
        }
        while over - ok > 1 {
            let mid = ok + (over - ok) / 2;
            if p.quote(mid) > 0 {
                ok = mid;
            } else {
                over = mid;
            }
        }
        ok
    };
    let (a, b) = (turn(&priced[0]), turn(&priced[1]));
    // Past either alone, well within both.
    let amount = a.max(b) + (a.min(b) / 2);
    assert!(amount < a + b);
    let mut coarse = [0u64; dad_wire::consts::MAX_JIT_MEMBERS];
    assert_eq!(
        jit::split_any(amount, 2, 2, |i, x| priced[i].quote(x), &mut coarse),
        0,
        "the quarters find nothing"
    );
    let (steps, own) = lands_at_its_quotes(
        &s,
        &group,
        input,
        amount,
        2,
        &format!("{amount} past one turn of either"),
    );
    println!(
        "past one turn of either ({a}, {b}): {amount} taken {:?}, program own {own}",
        steps.iter().map(|r| r.actual_in).collect::<Vec<_>>()
    );
    // Each pool alone, past its first turn, within its walk: the kernel
    // walks across its ticks and the pool pays its module's quote.
    for (k, (&pool, one_turn)) in group.iter().zip([a, b]).enumerate() {
        let walked = Priced::of(&s.market.bench, &reads(&s, pool, &input));
        if walked.crosses.is_empty() {
            println!("{}: no walk offered", s.pools[pool].info().name);
            continue;
        }
        let past = one_turn + one_turn / 4;
        if walked.quote(past) == 0 {
            println!("{}: {past} is past its walk too", s.pools[pool].info().name);
            continue;
        }
        let (steps, own) = lands_at_its_quotes(
            &s,
            &[pool],
            input,
            past,
            1,
            &format!("{past} across a tick of pool {k}"),
        );
        assert_eq!(steps[0].actual_in, past);
        println!(
            "{}: walked {past} across its ticks, program own {own}",
            s.pools[pool].info().name
        );
    }
}

/// **A group the kernels cannot price at the quote is not sent**: the
/// two concentrated pools for more than one turn of both together. The
/// program shares the input by sixteenths, each candidate within its turn,
/// and finds no sharing that serves it whole, so it refuses the group
/// (`LegRate` of its first step); the router's price of the group is that
/// nothing, and the router does not fold it.
#[test]
fn a_group_the_kernels_price_at_nothing_is_refused_and_priced_at_nothing() {
    let s = scene();
    let input = WRAPPED_SOL_MINT;
    let group = [ORCA, CLMM];
    // Past one turn of each, together.
    let mut amount = ladder(&s, &input)[3];
    loop {
        let priced: Vec<Priced> = group
            .iter()
            .map(|&p| Priced::of(&s.market.bench, &reads(&s, p, &input)))
            .collect();
        let mut out = [0u64; dad_wire::consts::MAX_JIT_MEMBERS];
        if jit::split_fine(amount, 2, 2, |i, x| priced[i].quote(x), &mut out) == 0 {
            break;
        }
        amount = amount.checked_mul(2).unwrap();
    }
    for max_legs in [1, 2] {
        let (_, folded) = built(&s, &group, input, amount, 50, max_legs, None);
        assert_eq!(router_priced(&s, &folded), Some(0), "at most {max_legs}");
        let why = land(&s.market, &folded, &folded.instructions)
            .map(|_| ())
            .expect_err("the program refuses the group");
        let code = dad_wire::SwapError::LegRate(0).code();
        assert!(
            why.contains(&code.to_string()) || why.contains(&format!("{code:#x}")),
            "LegRate of the first step: {why}"
        );
    }
}

/// **A concentrated pool walked across its ticks, on each layout of tick
/// arrays a walk reads**: Orca Whirlpool's fixed arrays, Raydium CLMM's
/// (none into Orca's dynamic ones), each way the module offers the walk. An amount past the first
/// turn and within the walk, as a group of one: the program prices it as
/// the walk does, the pool pays its module's quote, and the router's price
/// is what the program paid. Returns the directions walked.
fn walks(venue: &'static dyn Venue, case: &str) -> Vec<String> {
    let mut market = Market::of(&[case]);
    let deploy = market.deploy(&[venue]);
    let pool = market.pool(venue);
    let pair = pool.pair();
    let trader = market.bench.trader;
    for side in [pair.base, pair.quote] {
        if side.mint != WRAPPED_SOL_MINT {
            market
                .bench
                .fund(&trader, &side.mint, &side.token_program, u64::MAX / 4)
                .unwrap();
        }
    }
    let s = Scene {
        market,
        deploy,
        pools: vec![pool.clone()],
        usdc: pair.quote.mint,
    };
    let mut walked = Vec::new();
    for input in [pair.base.mint, pair.quote.mint] {
        let Some(r) = pool.jit(&input, &s.market.bench.chain(), &s.market.bench.clock()) else {
            continue;
        };
        let priced = Priced::of(&s.market.bench, &r);
        if priced.crosses.is_empty() {
            println!("{case} {input}: one turn");
            continue;
        }
        let one = Priced {
            bins: None,
            crosses: Vec::new(),
            ..Priced::of(&s.market.bench, &r)
        };
        let most = |p: &Priced| -> u64 {
            let (mut ok, mut over) = (1u64, 2u64);
            while p.quote(ok) == 0 && ok < 1 << 50 {
                ok *= 2;
                over = ok * 2;
            }
            while p.quote(over) > 0 {
                ok = over;
                over *= 2;
            }
            while over - ok > 1 {
                let mid = ok + (over - ok) / 2;
                if p.quote(mid) > 0 {
                    ok = mid;
                } else {
                    over = mid;
                }
            }
            ok
        };
        let (turn, walk) = (most(&one), most(&priced));
        assert!(walk > turn, "{case}: the walk serves past the turn");
        let amount = turn + (walk - turn) / 2;
        let what = format!("{case}: {amount} of {input} across its ticks");
        let quoted = module_quote(&s.market.bench, &*pool, input, amount);
        assert_eq!(
            priced.quote(amount),
            quoted,
            "{what}: the walk quotes as the module"
        );
        let (_, folded) = built(&s, &[0], input, amount, 50, 1, None);
        assert_eq!(
            router_priced(&s, &folded),
            Some(quoted),
            "{what}: the router's price"
        );
        let ran = land(&s.market, &folded, &folded.instructions)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        let steps = event(&ran.outcome.logs);
        assert_eq!(steps[0].actual_in, amount, "{what}");
        let native_out = pair.other(&input).is_some_and(|o| o.native);
        if !native_out {
            assert_eq!(
                steps[0].actual_out, quoted,
                "{what}: pays its module's quote"
            );
        }
        let program = folded.instructions[usize::from(folded.swaps[0])].program_id;
        let own = own_burn(&ran.outcome.logs, &program, 0).unwrap();
        let declared = declared_envelope(&s.market.bench, &folded, 0);
        assert!(own <= declared, "{what}: burnt {own}, declared {declared}");
        println!(
            "{what}: turn {turn}, walk {walk}, paid {}, program own {own} of {declared}",
            steps[0].actual_out
        );
        walked.push(format!("{case} {input}"));
    }
    walked
}

#[test]
fn each_layout_of_tick_arrays_is_walked() {
    let mut all = Vec::new();
    for (venue, case) in [
        (
            &dad_venue_orca_whirlpool::MODULE as &'static dyn Venue,
            "orca-whirlpool-sol-usdc",
        ),
        (&dad_venue_raydium_clmm::MODULE, "raydium-clmm-sol-usdc"),
    ] {
        let got = walks(venue, case);
        assert!(!got.is_empty(), "{case}: walked one way at least");
        all.extend(got);
    }
    // Orca's dynamic arrays move a tick's bytes when one before it is
    // initialized or closed: no walk reads into one.
    assert!(
        walks(
            &dad_venue_orca_whirlpool::MODULE,
            "orca-whirlpool-dynamic-arrays"
        )
        .is_empty(),
        "a walk into a dynamic array"
    );
    println!("walked: {all:?}");
}

/// **Kernel 4 on Meteora DLMM pairs, each way, as groups of one**: at a
/// sixteenth, a half and all of what the kernel serves across its bins,
/// the kernel quotes as the module, the pair pays its module's quote, and
/// the router's price is what the program paid. Returns the directions.
fn bins_pay(case: &str) -> Vec<String> {
    let venue: &'static dyn Venue = &dad_venue_meteora_dlmm::MODULE;
    let mut market = Market::of(&[case]);
    let deploy = market.deploy(&[venue]);
    let pool = market.pool(venue);
    let pair = pool.pair();
    let trader = market.bench.trader;
    for side in [pair.base, pair.quote] {
        if side.mint != WRAPPED_SOL_MINT {
            market
                .bench
                .fund(&trader, &side.mint, &side.token_program, u64::MAX / 4)
                .unwrap();
        }
    }
    let s = Scene {
        market,
        deploy,
        pools: vec![pool.clone()],
        usdc: pair.quote.mint,
    };
    let mut proved = Vec::new();
    for input in [pair.base.mint, pair.quote.mint] {
        let Some(r) = pool.jit(&input, &s.market.bench.chain(), &s.market.bench.clock()) else {
            println!("{case} {input}: no candidate");
            continue;
        };
        let priced = Priced::of(&s.market.bench, &r);
        let (mut ok, mut over) = (1u64, 2u64);
        while priced.quote(ok) == 0 && ok < 1 << 50 {
            ok *= 2;
            over = ok * 2;
        }
        while priced.quote(over) > 0 {
            ok = over;
            over *= 2;
        }
        while over - ok > 1 {
            let mid = ok + (over - ok) / 2;
            if priced.quote(mid) > 0 {
                ok = mid;
            } else {
                over = mid;
            }
        }
        for amount in [ok / 16, ok / 2, ok] {
            if priced.quote(amount) == 0 {
                continue;
            }
            let what = format!("{case}: {amount} of {input}");
            let quoted = module_quote(&s.market.bench, &*pool, input, amount);
            assert_eq!(
                priced.quote(amount),
                quoted,
                "{what}: the kernel quotes as the module"
            );
            let (_, folded) = built(&s, &[0], input, amount, 50, 1, None);
            assert_eq!(
                router_priced(&s, &folded),
                Some(quoted),
                "{what}: the router's price"
            );
            let ran = land(&s.market, &folded, &folded.instructions)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let steps = event(&ran.outcome.logs);
            assert_eq!(steps[0].actual_in, amount, "{what}");
            if !pair.other(&input).is_some_and(|o| o.native) {
                assert_eq!(
                    steps[0].actual_out, quoted,
                    "{what}: pays its module's quote"
                );
            }
            let program = folded.instructions[usize::from(folded.swaps[0])].program_id;
            let own = own_burn(&ran.outcome.logs, &program, 0).unwrap();
            let declared = declared_envelope(&s.market.bench, &folded, 0);
            assert!(own <= declared, "{what}: burnt {own}, declared {declared}");
            println!(
                "{what}: paid {}, program own {own} of {declared}",
                steps[0].actual_out
            );
        }
        proved.push(format!("{case} {input}"));
    }
    proved
}

#[test]
fn every_bin_pair_pays_what_its_module_quotes_each_way() {
    let mut all = Vec::new();
    for case in [
        "meteora-dlmm-sol-usdc",
        "meteora-dlmm-fee-in-y",
        "meteora-dlmm-volatile",
        "meteora-dlmm-limit-orders",
        "meteora-dlmm-holes",
        "meteora-dlmm-wide",
        "meteora-dlmm-stable",
        "meteora-dlmm-far",
    ] {
        all.extend(bins_pay(case));
    }
    println!("proved: {} {all:?}", all.len());
    assert!(all.len() >= 8, "{all:?}");
}

/// **A DLMM pair in a group with other kernels**, shared by sixteenths:
/// each candidate called pays its module's quote, the router's price is
/// what the program paid, and the program burns within what the group
/// declares.
#[test]
fn a_bin_pair_shares_a_group_with_the_other_kernels() {
    let s = scene();
    let mut dlmm_called = false;
    for input in [WRAPPED_SOL_MINT, s.usdc] {
        for amount in ladder(&s, &input) {
            for group in [vec![DLMM, ORCA], vec![DLMM, CLMM, CPMM]] {
                let what = format!("{amount} of {input}, {group:?}");
                let served = shares(&s, &group, &input, amount, 2);
                let (steps, own) = lands_at_its_quotes(&s, &group, input, amount, 2, &what);
                dlmm_called |= group.iter().zip(&served).any(|(&p, &a)| p == DLMM && a > 0);
                println!(
                    "{what}: shares {served:?}, own {own}, {} called",
                    steps.iter().filter(|r| r.actual_in > 0).count()
                );
            }
        }
    }
    assert!(dlmm_called, "the pair takes a share");
}

/// What every `swap` event in `logs` says its venues paid together.
fn paid_all(logs: &[String]) -> u64 {
    let mut paid = 0u64;
    for line in logs {
        if let Some(fields) = line.strip_prefix("Program data: ") {
            for f in fields.split(' ') {
                let Some(bytes) = dad_conformance::rpc::unbase64(f) else {
                    continue;
                };
                if let Some(v) = EventView::parse(&bytes) {
                    paid += v.steps().map(|r| r.actual_out).sum::<u64>();
                }
            }
        }
    }
    paid
}

/// `instructions` on `bench`, the compute a transaction may have: what the
/// venues paid, or why it failed.
fn run_on(bench: &Bench, instructions: &[Instruction]) -> Result<u64, String> {
    let mut ixs = instructions.to_vec();
    let limit = dad_tx::ix::compute_budget(1_400_000, 0).remove(0);
    match ixs
        .iter_mut()
        .find(|ix| ix.program_id == limit.program_id && ix.data.first() == Some(&2))
    {
        Some(ix) => *ix = limit,
        None => ixs.insert(0, limit),
    }
    bench.clone().send(&ixs).map(|o| paid_all(&o.logs))
}

/// The split of `group` and the same folded with the split's shares given
/// to the program ([`dad_wire::consts::JIT_SPLIT_SHARES`]).
fn built_given(s: &Scene, group: &[usize], input: Address, amount: u64) -> (Built, Built) {
    let (split, _) = built(s, group, input, amount, 50, group.len() as u8, None);
    let all: Vec<JitReads> = group.iter().map(|&p| reads(s, p, &input)).collect();
    let legs = group.len() as u8 | dad_wire::consts::JIT_SPLIT_SHARES;
    let folded = dad_assembler::jit::fold(&split, &all, legs, None).unwrap();
    (split, folded)
}

/// **A group never does worse than the split it replaces**: on the state
/// it was built on and on one where a pool's price moved before the
/// landing, past the kernels' capacity too, every group lands wherever its
/// split lands and pays at least what the split pays. Where the program's
/// own sharing pays less than the split's shares, or its kernels cannot
/// price it, it runs the split's shares, each held to its route's minimum.
#[test]
fn a_group_never_does_worse_than_its_split() {
    let s = scene();
    let (mut own, mut theirs, mut moved_runs) = (0, 0, 0);
    for input in [WRAPPED_SOL_MINT, s.usdc] {
        let mut amounts = ladder(&s, &input);
        amounts.push(amounts[3] * 40);
        for amount in amounts {
            for group in [
                vec![CPMM, V4],
                vec![ORCA, CLMM],
                vec![CPMM, V4, ORCA, CLMM],
                vec![DLMM, ORCA],
                vec![DLMM, CLMM, CPMM],
            ] {
                let (split, folded) = built_given(&s, &group, input, amount);
                // As built, and with each pool's price moved against the
                // trader before the landing: half the amount swapped on it.
                let mut states = vec![(None, s.market.bench.clone())];
                for &p in &group {
                    let first = alone(&s, p, input, amount / 2, 10_000);
                    let mut bench = s.market.bench.clone();
                    if run_on(&bench, &first.instructions).is_ok() {
                        let mut ixs = first.instructions.clone();
                        let limit = dad_tx::ix::compute_budget(1_400_000, 0).remove(0);
                        if let Some(ix) = ixs.iter_mut().find(|ix| {
                            ix.program_id == limit.program_id && ix.data.first() == Some(&2)
                        }) {
                            *ix = limit;
                        }
                        bench.send(&ixs).unwrap();
                        states.push((Some(p), bench));
                    }
                }
                for (moved, bench) in &states {
                    let what = format!("{amount} of {input}, {group:?}, {moved:?} moved");
                    let unfolded = run_on(bench, &split.instructions);
                    let grouped = run_on(bench, &folded.instructions);
                    if moved.is_some() {
                        moved_runs += 1;
                    }
                    match (&unfolded, &grouped) {
                        (Ok(a), Ok(b)) => {
                            assert!(b >= a, "{what}: the group paid {b}, the split {a}");
                            if b > a {
                                own += 1;
                            } else {
                                theirs += 1;
                            }
                        }
                        (Ok(a), Err(why)) => {
                            panic!("{what}: the split lands ({a}), the group not: {why}")
                        }
                        (Err(why), _) => {
                            println!(
                                "{what}: the split does not land: {}",
                                why.chars().take(160).collect::<String>()
                            );
                        }
                    }
                }
            }
        }
    }
    println!("the group paid more {own} times, as much {theirs}; {moved_runs} on a moved pool");
    assert!(own > 0 && moved_runs > 0);
}
