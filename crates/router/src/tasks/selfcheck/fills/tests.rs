//! **The model against real fills**, held on a router of the kit's
//! made-up venues: trades pushed into the writer's queue as a feed that
//! names each write's transaction pushes them, each pool's state before
//! kept (one pool in one), slots moving the head past them.
//!
//! The kit's venues have no decoder: a fill is read from the payer's
//! balances of a one-instruction swap, and a test that needs a decoder
//! gives one of its own.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_api::{ReadyView, Warning};
use dad_decode::{CallAt, Cx, Decode, Identity, Kind, Records, Undecoded};
use dad_metrics::Report;
use dad_search::route::{Fixed, Route, Step};
use dad_source::{
    AccountWrite, BalanceWrite, Event, IxSeen, SlotSeen, SlotStatus, TxSeen, WriteOrder,
};
use dad_store::Got;
use dad_testkit::accounts::{address, Chain, Mint};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::KIT_VAULTS;
use dad_token::address::{CLOCK_SYSVAR, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{Accounts, Address, Held, Mode, Query, Venue, Walk};

use crate::start::{begin, Inside};
use crate::tasks::cold::tests::{clock, keys_of, kit, push, wait, USD};
use crate::tasks::selfcheck::lock;
use crate::tasks::selfcheck::tests::Node;
use crate::{Extras, Module, Router, Settings};

/// The kit's vaults' place among [`kit`]'s modules.
const VAULTS: usize = 1;

/// The payer of every trade.
fn payer() -> Address {
    address("fills payer")
}

/// The coin of these tests' pool.
fn coin() -> Address {
    address("fills coin")
}

/// The pool of these tests: the coin against wrapped SOL, at `fee` bps.
fn spec(fee: u16) -> VaultsSpec {
    VaultsSpec::new(
        address("fills pool"),
        coin(),
        WRAPPED_SOL_MINT,
        [1 << 40, 1 << 40],
    )
    .fee(fee)
}

fn chain_of(spec: &VaultsSpec) -> Chain {
    let mut chain = Chain::new();
    chain
        .put(WRAPPED_SOL_MINT, Mint::spl(9).account())
        .put(USD, Mint::spl(6).account())
        .put(coin(), Mint::spl(6).account())
        .put(CLOCK_SYSVAR, clock(10));
    spec.put(&mut chain);
    chain
}

/// **A router of `modules` holding `spec`'s pool**, every pool's state
/// before kept, `settings` changed by `set`.
fn router_of(modules: Vec<Module>, spec: &VaultsSpec, set: impl FnOnce(&mut Settings)) -> Router {
    router_with(modules, spec, &Chain::new(), set)
}

/// [`router_of`], the node holding `more` beside.
fn router_with(
    modules: Vec<Module>,
    spec: &VaultsSpec,
    more: &Chain,
    set: impl FnOnce(&mut Settings),
) -> Router {
    router_told(modules, spec, more, Extras::default(), set)
}

/// [`router_with`], with the extras of a build.
fn router_told(
    modules: Vec<Module>,
    spec: &VaultsSpec,
    more: &Chain,
    extras: Extras,
    set: impl FnOnce(&mut Settings),
) -> Router {
    router_and_node(modules, spec, more, extras, set).0
}

/// [`router_told`], and the node it reads.
fn router_and_node(
    modules: Vec<Module>,
    spec: &VaultsSpec,
    more: &Chain,
    extras: Extras,
    set: impl FnOnce(&mut Settings),
) -> (Router, Arc<Node>) {
    let mut settings = Settings::default();
    settings.selfcheck.sample = 1;
    // The kit's modules name no build of their programs: unverified
    // for good, they are quoted as an operator's `warn` has them.
    settings.verify.on_unverified = crate::settings::OnUnverified::Warn;
    set(&mut settings);
    let chain = chain_of(spec);
    let mut node_chain = chain.clone();
    for (key, held) in more.iter() {
        node_chain.put(*key, held.clone());
    }
    let node = Arc::new(Node::of(node_chain));
    let router = begin(
        modules,
        settings,
        Vec::new(),
        node.clone(),
        None,
        extras,
        Inside::default(),
    )
    .expect("starts");
    push(
        &router,
        &chain,
        &[CLOCK_SYSVAR, WRAPPED_SOL_MINT, coin()],
        10,
    );
    push(&router, &chain, &keys_of(spec), 12);
    slots(&router, 10, 13);
    assert!(wait(&router, |r| matches!(
        r.store().get(&spec.state.quote_vault),
        Got::Present(..)
    )));
    (router, node)
}

fn slots(router: &Router, from: u64, to: u64) {
    slots_marked(router, from, to, SlotStatus::Confirmed);
}

/// Slots `from..=to` pushed, each processed, then each said `then` (as a
/// feed says it, to the tasks that read what it pushes).
fn slots_marked(router: &Router, from: u64, to: u64, then: SlotStatus) {
    let mut queue = router.ctx.queue.lock().unwrap();
    for slot in from..=to {
        for status in [SlotStatus::Processed, then] {
            let e = Event::Slot(SlotSeen {
                slot,
                parent: Some(slot - 1),
                status,
            });
            crate::ctx::Task::pushed(&router.ctx.tasks.selfcheck, &e);
            if status == SlotStatus::Processed || then != SlotStatus::Dead {
                let _ = dad_source::Sink::push(&mut *queue, e);
            }
        }
    }
}

/// The signature of the `n`-th trade.
fn signature(n: u32) -> [u8; 64] {
    let mut s = [0u8; 64];
    s[..4].copy_from_slice(&n.to_le_bytes());
    s[4] = 0xF1;
    s
}

/// **What `spec`'s pool pays now** for `amount` of the coin, exact-in.
fn pays(spec: &VaultsSpec, amount: u64) -> u64 {
    let chain = chain_of(spec);
    let pool = KIT_VAULTS.open(&spec.candidate(), &chain).expect("opens");
    pool.quote(&Query {
        accounts: &chain,
        clock: &dad_testkit::CLOCK,
        input: coin(),
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })
    .expect("pays")
    .amount
}

/// The swap's one instruction: the kit's vaults' exact-in, naming the
/// payer and the pool's accounts.
fn swap_ix(spec: &VaultsSpec) -> (Vec<Address>, Vec<IxSeen>) {
    let keys = vec![
        payer(),
        KIT_VAULTS.info().program,
        TOKEN_PROGRAM,
        spec.key,
        spec.state.base_vault,
        spec.state.quote_vault,
    ];
    let ix = vec![
        IxSeen {
            program: 1,
            accounts: vec![0, 3, 4, 5],
            data: vec![0, 1, 0, 0, 0, 0, 0, 0, 0],
            outer: 0,
            inner: None,
            stack_height: Some(1),
        },
        IxSeen {
            program: 2,
            accounts: vec![0],
            data: vec![3],
            outer: 0,
            inner: Some(0),
            stack_height: Some(2),
        },
    ];
    (keys, ix)
}

/// **The `n`-th trade on `spec`'s pool at `slot`**: `amount` of the coin
/// in, and what the program paid, `paid` of what the module quotes on the
/// state before; its writes of the pool's vaults named by its signature,
/// then, where `with_tx`, the transaction with the payer's balances.
/// `spec` is left as the trade left the pool; what was paid is given
/// back.
fn trade(
    router: &Router,
    spec: &mut VaultsSpec,
    n: u32,
    slot: u64,
    amount: u64,
    paid: impl Fn(u64) -> u64,
    with_tx: bool,
) -> u64 {
    trade_through(router, spec, n, slot, amount, paid, with_tx, None)
}

/// [`trade`], the swap called by the program `route` where one is given:
/// its top-level instruction the route's, naming the pool, its data the
/// vaults' exact-out byte, the vaults' swap under it.
#[expect(clippy::too_many_arguments, reason = "trade's, and the route")]
fn trade_through(
    router: &Router,
    spec: &mut VaultsSpec,
    n: u32,
    slot: u64,
    amount: u64,
    paid: impl Fn(u64) -> u64,
    with_tx: bool,
    route: Option<Address>,
) -> u64 {
    trade_seen(router, spec, n, slot, amount, paid, with_tx, route, |_| {})
}

/// [`trade_seen`], nothing pushed: the writes of the pool's vaults, the
/// transaction, and what was paid.
fn swapped(
    spec: &mut VaultsSpec,
    n: u32,
    slot: u64,
    amount: u64,
    paid: impl Fn(u64) -> u64,
    route: Option<Address>,
    edit: impl FnOnce(&mut TxSeen),
) -> (Vec<Event>, TxSeen, u64) {
    let out = paid(pays(spec, amount));
    spec.reserves = [spec.reserves[0] + amount, spec.reserves[1] - out];
    let chain = chain_of(spec);
    let sig = signature(n);
    let mut cause = [0u8; 8];
    cause.copy_from_slice(&sig[..8]);
    let mut writes = Vec::new();
    for key in [spec.state.base_vault, spec.state.quote_vault] {
        let Held::Present(a) = Accounts::get(&chain, &key) else {
            panic!("a vault");
        };
        writes.push(Event::Account(AccountWrite {
            key,
            owner: a.owner,
            lamports: a.lamports,
            data: a.data,
            slot,
            order: WriteOrder::UNKNOWN,
            cause: Some(cause),
        }));
    }
    let (mut keys, mut instructions) = swap_ix(spec);
    if let Some(route) = route {
        keys.push(route);
        let top = IxSeen {
            program: (keys.len() - 1) as u8,
            accounts: vec![0, 3],
            data: vec![1],
            outer: 0,
            inner: None,
            stack_height: Some(1),
        };
        for (at, ix) in instructions.iter_mut().enumerate() {
            ix.inner = Some(at as u16);
            ix.stack_height = ix.stack_height.map(|h| h + 1);
        }
        instructions.insert(0, top);
    }
    let balance = |mint, before: u64, after: u64| BalanceWrite {
        account: address(&format!("fills payer {mint}")),
        mint,
        wallet: payer(),
        token_program: TOKEN_PROGRAM,
        amount: after,
        before: Some(before),
        slot,
        tx_index: n,
    };
    let mut tx = TxSeen {
        signature: sig,
        slot,
        index: n,
        ok: true,
        writable: vec![true; keys.len()],
        signers: None,
        keys,
        instructions,
        balances: vec![
            balance(coin(), 1 << 50, (1 << 50) - amount),
            balance(WRAPPED_SOL_MINT, 0, out),
            // The pool's vaults, the other way.
            BalanceWrite {
                account: spec.state.base_vault,
                wallet: spec.key,
                ..balance(coin(), spec.reserves[0] - amount, spec.reserves[0])
            },
            BalanceWrite {
                account: spec.state.quote_vault,
                wallet: spec.key,
                ..balance(WRAPPED_SOL_MINT, spec.reserves[1] + out, spec.reserves[1])
            },
        ],
    };
    edit(&mut tx);
    (writes, tx, out)
}

/// [`trade_through`], the transaction as `edit` leaves it.
#[expect(clippy::too_many_arguments, reason = "trade_through's, and the edit")]
fn trade_seen(
    router: &Router,
    spec: &mut VaultsSpec,
    n: u32,
    slot: u64,
    amount: u64,
    paid: impl Fn(u64) -> u64,
    with_tx: bool,
    route: Option<Address>,
    edit: impl FnOnce(&mut TxSeen),
) -> u64 {
    let (writes, tx, out) = swapped(spec, n, slot, amount, paid, route, edit);
    let mut queue = router.ctx.queue.lock().unwrap();
    for write in writes {
        let _ = dad_source::Sink::push(&mut *queue, write);
    }
    if with_tx {
        let _ = dad_source::Sink::push(&mut *queue, Event::Transaction(tx));
    }
    out
}

/// The counters and gauges of the router's report named `name`, by
/// their labels.
#[derive(Default)]
struct Series(String, BTreeMap<Vec<(String, String)>, i64>);

impl Report for Series {
    fn counter(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: u64) {
        self.gauge(name, help, labels, i64::try_from(value).unwrap_or(i64::MAX));
    }

    fn gauge(&mut self, name: &str, _help: &str, labels: &[(&str, &str)], value: i64) {
        if name == self.0 {
            let labels = labels
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            self.1.insert(labels, value);
        }
    }

    fn histogram(&mut self, _: &str, _: &str, _: &[(&str, &str)], _: &dad_metrics::Histogram) {}
}

/// The fills of the kit's vaults counted with `outcome`.
fn counted(router: &Router, outcome: &str) -> i64 {
    let mut s = Series("selfcheck_fills_total".to_string(), BTreeMap::new());
    router.report(&mut s);
    let key = vec![
        ("venue".to_string(), KIT_VAULTS.info().name.to_string()),
        ("outcome".to_string(), outcome.to_string()),
    ];
    s.1.get(&key).copied().unwrap_or(0)
}

/// The series `name` with no label.
fn total(router: &Router, name: &str) -> i64 {
    let mut s = Series(name.to_string(), BTreeMap::new());
    router.report(&mut s);
    s.1.get(&Vec::new()).copied().unwrap_or(0)
}

/// What the kit's vaults' fills say, as `/venues` writes it.
fn verdict(router: &Router) -> String {
    router
        .ctx
        .tasks
        .selfcheck
        .oracle(VAULTS, "Kit Vaults")
        .verdict
}

fn held_out(router: &Router) -> bool {
    router
        .held_out()
        .has(dad_search::market::VenueIx(VAULTS as u16))
}

fn warned(view: &ReadyView, code: Warning) -> Vec<String> {
    view.warnings
        .iter()
        .filter(|w| w.code == code)
        .map(|w| format!("{:?}: {}", w.name, w.detail))
        .collect()
}

/// A trade to warm the pool's state before: its state before was read
/// at the start, which no transaction proves, and is counted so.
fn warm(router: &Router, spec: &mut VaultsSpec) {
    trade(router, spec, 0, 20, 1_000_000, |q| q, true);
    slots(router, 14, 23);
    assert!(
        wait(router, |r| counted(r, "unproven") == 1),
        "unproven: {}",
        counted(router, "unproven")
    );
}

/// **A fill the module quotes to the atom, on the state the transaction
/// found**, is exact and the venue green; the latest state, which the
/// trade moved, would not have matched. A state before no transaction
/// published is not judged, and counted.
#[test]
fn a_fill_is_judged_on_the_state_its_transaction_found() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    assert_eq!(verdict(&router), "nodata", "the unproven is not judged");
    let after = pays(&spec, 50_000_000);
    trade(&router, &mut spec, 1, 30, 50_000_000, |q| q, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "exact") == 1));
    assert_ne!(pays(&spec, 50_000_000), after, "the trade moved the pool");
    assert_eq!(verdict(&router), "green");
    assert!(!held_out(&router));
    let o = router.ctx.tasks.selfcheck.oracle(VAULTS, "Kit Vaults");
    assert_eq!((o.fills, o.model_n, o.model_abs_max_bps), (1, 1, 0));
    assert_eq!(total(&router, "oracle_red_venues"), 0);
    // The writer remembers the one pool's last publish; no build queued.
    assert_eq!(total(&router, "selfcheck_befores_tracked"), 1);
    assert_eq!(total(&router, "ledger_queued"), 0);
    router.stop();
}

/// Keeps the trades an observer is told of.
#[derive(Clone, Default)]
struct Told(Arc<std::sync::Mutex<Vec<crate::TradeRecord>>>);

impl crate::Observer for Told {
    fn judged(&self, trade: &crate::TradeRecord) {
        lock(&self.0).push(trade.clone());
    }
}

/// **An observer is told of every trade looked at**, with what the chain
/// did, what the router quotes for it, and the word it is counted under;
/// of one not judged, why, and no quote.
#[test]
fn an_observer_is_told_of_each_trade_looked_at() {
    let mut spec = spec(30);
    let told = Told::default();
    let mut extras = Extras::default();
    extras.observers.push(Box::new(told.clone()));
    let router = router_told(kit(), &spec, &Chain::new(), extras, |_| {});
    warm(&router, &mut spec);
    let amount = 50_000_000;
    let out = trade(&router, &mut spec, 1, 30, amount, |q| q, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |_| lock(&told.0).len() == 2));
    let mut trades = lock(&told.0).clone();
    trades.sort_by_key(|t| t.slot);
    let [first, second] = trades.as_slice() else {
        panic!("{trades:?}");
    };
    assert_eq!((first.slot, first.verdict), (20, "unproven"));
    assert_eq!((first.quoted, first.bps), (None, None));
    assert_eq!((second.slot, second.verdict), (30, "exact"));
    assert_eq!(second.pool, spec.key);
    assert_eq!(second.venue, KIT_VAULTS.info().name);
    assert_eq!(
        second.fill,
        Some([(coin(), amount), (WRAPPED_SOL_MINT, out)])
    );
    assert_eq!(second.quoted, Some((Mode::ExactIn, out)));
    assert_eq!(second.bps, Some(0));
    router.stop();
}

/// **Two trades of a vault pool in one slot are judged, each on its own
/// balances before**: the order within the slot is no proof of the vaults
/// each found, the transaction's balances are. A third, in a slot where
/// another transaction wrote the pool's own account, is still
/// `other_writer`.
///
/// Red (the balances not read): both of the first slot `other_writer`.
#[test]
fn two_trades_of_a_vault_pool_in_one_slot_are_judged_on_their_balances() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    // Falling places cannot prove the order: only the balances can.
    trade(&router, &mut spec, 2, 30, 50_000_000, |q| q, true);
    trade(&router, &mut spec, 1, 30, 40_000_000, |q| q, true);
    // Slot events can move the head before the writer publishes the
    // pending transaction. Both publishes must precede the first look.
    assert!(wait(&router, |r| total(r, "selfcheck_fills_offered_total") == 3));
    slots(&router, 24, 33);
    let seen = |r: &Router| (counted(r, "exact"), counted(r, "other_writer"));
    let looked = |r: &Router| counted(r, "exact") + counted(r, "other_writer") == 2;
    assert!(wait(&router, looked), "{:?}", seen(&router));
    assert_eq!(seen(&router), (2, 0));
    // Another transaction of the next slot sets the pool's fee.
    spec = spec.fee(31);
    let Held::Present(pool) = Accounts::get(&chain_of(&spec), &spec.key) else {
        panic!("the pool");
    };
    let _ = dad_source::Sink::push(
        &mut *router.ctx.queue.lock().unwrap(),
        Event::Account(AccountWrite {
            key: spec.key,
            owner: pool.owner,
            lamports: pool.lamports,
            data: pool.data,
            slot: 40,
            order: WriteOrder::UNKNOWN,
            cause: Some([9; 8]),
        }),
    );
    trade(&router, &mut spec, 3, 40, 30_000_000, |q| q, true);
    slots(&router, 34, 43);
    assert!(wait(&router, |r| seen(r) == (2, 1)), "{:?}", seen(&router));
    assert_eq!(verdict(&router), "green");
    router.stop();
}

/// The trade moves the fee, but pays on the fee it found. Send the pool
/// write before the transaction names its place: if the writer publishes
/// the write at its own boundary, the transaction fills in its place.
fn trade_moving_fee(router: &Router, spec: &mut VaultsSpec, n: u32, slot: u64, fee: u16) {
    let Held::Present(pool) = Accounts::get(&chain_of(&spec.fee(fee)), &spec.key) else {
        panic!("the pool");
    };
    let mut cause = [0u8; 8];
    cause.copy_from_slice(&signature(n)[..8]);
    let _ = dad_source::Sink::push(
        &mut *router.ctx.queue.lock().unwrap(),
        Event::Account(AccountWrite {
            key: spec.key,
            owner: pool.owner,
            lamports: pool.lamports,
            data: pool.data,
            slot,
            order: WriteOrder::UNKNOWN,
            cause: Some(cause),
        }),
    );
    trade(router, spec, n, slot, 50_000_000, |q| q, true);
    *spec = spec.fee(fee);
}

/// **Three trades of a pool whose own account moves at every trade, in
/// one slot, are each judged exact**, the order within the slot proven by
/// the transactions' places in it: each finds the fee the one before it
/// left, which no balance shows. The same three with their places
/// falling are `other_writer`.
///
/// Red (the places not read): the three `other_writer`.
#[test]
fn trades_of_a_pool_whose_account_moves_are_judged_in_their_places() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    for n in 1..=3u32 {
        trade_moving_fee(&router, &mut spec, n, 30, 30 + 10 * n as u16);
    }
    slots(&router, 24, 33);
    let seen = |r: &Router| (counted(r, "exact"), counted(r, "other_writer"));
    // Waited for until the three are looked at, whatever was made of them.
    let looked = |r: &Router, n: i64| seen(r).0 + seen(r).1 == n;
    assert!(wait(&router, |r| looked(r, 3)), "{:?}", seen(&router));
    assert_eq!(seen(&router), (3, 0));
    let kept = || lock(&router.ctx.tasks.selfcheck.venues).kept_fills(VAULTS);
    let before = kept();
    for n in [6, 5, 4u32] {
        trade_moving_fee(&router, &mut spec, n, 40, 30 + 10 * n as u16);
    }
    slots(&router, 34, 43);
    assert!(wait(&router, |r| looked(r, 6)), "{:?}", seen(&router));
    assert_eq!(seen(&router), (3, 3), "the places falling");
    // The three `other_writer` say nothing of whether the check can judge
    // the venue: none of them is kept in its window.
    assert_eq!(kept(), before);
    router.stop();
}

/// A pool that charges 9 % and fills what its module
/// quotes is green: no bar is on a fee.
#[test]
fn a_nine_percent_fee_that_fills_as_quoted_is_green() {
    let mut spec = spec(900);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    for n in 1..=3 {
        trade(
            &router,
            &mut spec,
            n,
            30 + u64::from(n),
            80_000_000,
            |q| q,
            true,
        );
    }
    slots(&router, 24, 40);
    assert!(wait(&router, |r| counted(r, "exact") == 3));
    assert_eq!(verdict(&router), "green");
    router.stop();
}

/// **One mismatch reds an unverified venue**: the kit's vaults run a
/// program no build of which is read, unverified and warned of; a fill
/// short of the quote on a state before no transaction proves is not
/// judged and moves nothing; one on a proven state turns it red at once,
/// held out of routes, in `red_pass` and warned `held_out`.
///
/// Red where an unproven state before is judged: red at the first.
#[test]
fn one_mismatch_reds_an_unverified_venue() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    assert!(router
        .held()
        .unverified
        .has(dad_search::market::VenueIx(VAULTS as u16)));
    // Short by 1 %, on the state read at the start.
    trade(&router, &mut spec, 0, 20, 50_000_000, |q| q - q / 100, true);
    slots(&router, 14, 23);
    assert!(wait(&router, |r| counted(r, "unproven") == 1));
    assert_eq!(verdict(&router), "nodata");
    assert!(!held_out(&router));
    trade(&router, &mut spec, 1, 30, 50_000_000, |q| q - q / 100, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "breach") == 1));
    assert_eq!(verdict(&router), "red");
    assert!(held_out(&router));
    assert!(wait(&router, |r| !r.ready().red_pass.is_empty()));
    let view = router.ready();
    assert_eq!(view.red_pass.len(), 1, "{:?}", view.red_pass);
    assert!(
        view.red_pass[0].starts_with("Kit Vaults: model +"),
        "{:?}",
        view.red_pass
    );
    assert_eq!(warned(&view, Warning::HeldOut).len(), 1);
    assert_eq!(total(&router, "oracle_red_venues"), 1);
    assert_eq!(total(&router, "oracle_breaches_total"), 1);
    // The fill it acted on is kept, once, said in the oracle and the log's.
    let kept = router.violations_since(0);
    assert_eq!(kept.len(), 1, "{kept:?}");
    let v = &kept[0];
    assert_eq!(
        (v.seq, v.venue, v.axis, v.slot),
        (1, "KitVaults", "model", 30)
    );
    assert_eq!(v.pool, spec.key);
    assert_eq!(v.signature, super::base58(&signature(1)));
    assert_eq!(v.real, v.quoted - v.quoted / 100, "{v:?}");
    assert!(v.bps >= 100, "{v:?}");
    assert!(router.violations_since(1).is_empty());
    let o = router.ctx.tasks.selfcheck.oracle(VAULTS, "Kit Vaults");
    assert_eq!(o.violations.len(), 1);
    assert_eq!(o.violations[0].signature, v.signature);
    assert_eq!(o.violations[0].real, v.real.to_string());
    router.stop();
}

/// **Base58 of a signature** as the chain's explorers say it.
#[test]
fn a_signature_is_said_in_base58() {
    assert_eq!(super::base58(&[0, 0, 1]), "112");
    assert_eq!(super::base58(b"Hello World"), "JxF12TrwUP45BMd");
    assert_eq!(super::base58(&[0; 4]), "1111");
}

/// **A red recovers in fills**: twenty clean fills after it, and the
/// venue is green and back in routes, its history kept. With
/// `selfcheck.stop_on_red` off, a red venue is not held out.
#[test]
fn a_red_recovers_in_clean_fills_and_stop_on_red_off_holds_nothing_out() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    trade(&router, &mut spec, 1, 30, 50_000_000, |q| q + q / 100, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| verdict(r) == "red"));
    assert!(held_out(&router));
    for n in 0..dad_selfcheck::verdict::RECOVER_CLEAN as u32 {
        let slot = 40 + u64::from(n);
        trade(&router, &mut spec, 2 + n, slot, 10_000_000, |q| q, true);
    }
    slots(&router, 34, 70);
    assert!(
        wait(&router, |r| verdict(r) == "green"),
        "{}",
        verdict(&router)
    );
    assert!(!held_out(&router));
    let o = router.ctx.tasks.selfcheck.oracle(VAULTS, "Kit Vaults");
    assert!(o.model_abs_max_bps >= 99, "the history is kept: {o:?}");
    router.stop();

    let mut spec = self::spec(30);
    let router = router_of(kit(), &spec, |s| s.selfcheck.stop_on_red = false);
    warm(&router, &mut spec);
    trade(&router, &mut spec, 1, 30, 50_000_000, |q| q + q / 100, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| verdict(r) == "red"));
    assert!(!held_out(&router));
    assert!(wait(&router, |r| r.ready().red_pass.len() == 1));
    assert!(warned(&router.ready(), Warning::HeldOut).is_empty());
    router.stop();
}

/// A trade the chain made on `spec`'s pool and the feed lost.
fn lost(spec: &mut VaultsSpec, amount: u64) {
    let out = pays(spec, amount);
    spec.reserves = [spec.reserves[0] + amount, spec.reserves[1] - out];
}

/// The feed says it lost writes from the slot `first` to `resume`.
fn announced(router: &Router, first: u64, resume: u64) {
    let gap = dad_source::Gap {
        last: first - 1,
        resume,
        cause: dad_source::GapCause::Announced,
    };
    let _ = dad_source::Sink::push(&mut *router.ctx.queue.lock().unwrap(), Event::Gap(gap));
}

/// **Holes in a row judge no sound module wrong.** In each, a trade the
/// feed gives, one it loses in the same slot, the hole said to end at that
/// slot, and a trade of the next slot: the state the last found is not the
/// one held, which the slot of the hole's end does not tell. None of these
/// is judged; a trade after the holes, on a state of after them, is.
///
/// Red (a state of the hole's last slot taken for whole): past the bar,
/// the venue red and held out.
#[test]
fn holes_in_a_row_hold_no_sound_venue_out() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    let mut n = 0;
    let mut swap = |spec: &mut VaultsSpec, slot| {
        n += 1;
        trade_moving_fee(&router, spec, n, slot, 30 + (n % 2) as u16);
    };
    for hole in 0..6 {
        let slot = 30 + 4 * hole;
        swap(&mut spec, slot);
        lost(&mut spec, 1 << 36);
        announced(&router, slot, slot);
        let whole = |r: &Router| {
            let c = r.store().coverage();
            c.covered_since >= slot && !c.repairing()
        };
        assert!(wait(&router, whole), "repaired");
        swap(&mut spec, slot + 1);
    }
    for slot in 60..63 {
        swap(&mut spec, slot);
    }
    slots(&router, 24, 70);
    assert!(
        wait(&router, |r| counted(r, "exact") >= 2),
        "judged after the holes: {} exact, {} past the bar",
        counted(&router, "exact"),
        counted(&router, "breach")
    );
    assert_eq!(counted(&router, "breach"), 0, "{}", verdict(&router));
    assert_eq!(verdict(&router), "green");
    assert!(!held_out(&router));
    router.stop();
}

/// A route of one step of the kit's vaults on `spec`'s pool, as the
/// router would have answered it: `amount` of the coin for `out`.
fn routes(spec: &VaultsSpec, amount: u64, out: u64) -> Vec<Route> {
    let mut steps = Fixed::new();
    let _ = steps.push(Step {
        pool: spec.key,
        pool_id: dad_search::market::PoolId(0),
        venue: dad_search::market::VenueIx(VAULTS as u16),
        input: coin(),
        output: WRAPPED_SOL_MINT,
        amount_in: amount,
        amount_out: out,
        fee_amount: 0,
        fee_mint: coin(),
        walk: Walk::WIDEST,
        walk_steps: None,
        state_slot: 0,
        unverified: false,
    });
    vec![Route {
        steps,
        share_bps: 10_000,
    }]
}

/// The instructions of a build whose swap is the one [`trade`] lands.
fn built(spec: &VaultsSpec) -> Vec<dad_venue::Instruction> {
    let (keys, ixs) = swap_ix(spec);
    let ix = &ixs[0];
    vec![dad_venue::Instruction {
        program_id: keys[usize::from(ix.program)],
        accounts: ix
            .accounts
            .iter()
            .map(|a| dad_venue::AccountMeta::new(keys[usize::from(*a)], *a == 0))
            .collect(),
        data: ix.data.clone(),
    }]
}

/// **Drift never excludes**: a build the router answered, joined to the
/// transaction that lands with its instructions, quoted far from what
/// the same amount quotes now: the drift is counted and said, the venue
/// stays green and in routes. A build whose program took more than its
/// first leg named is a fault of the wire: red.
///
/// Red where drift turns a venue red: held out.
#[test]
fn drift_never_excludes_and_a_wire_fault_is_red() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    let check = &router.ctx.tasks.selfcheck;
    let amount = 50_000_000;
    // Quoted then at twice what it pays: far past the drift's bar.
    let then = 2 * pays(&spec, amount);
    check.authored(
        &built(&spec),
        &routes(&spec, amount, then),
        Mode::ExactIn,
        false,
        25,
    );
    trade(&router, &mut spec, 1, 30, amount, |q| q, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "drift") == 1));
    assert!(wait(&router, |r| counted(r, "exact") == 1));
    assert_eq!(total(&router, "ledger_joined_total"), 1);
    assert_eq!(total(&router, "ledger_queued"), 1, "kept by its slot");
    assert_eq!(verdict(&router), "green");
    assert!(!held_out(&router));
    // Twice what it pays now: 10,000 bps, and a little more as the trade
    // moved the pool.
    let drift = router
        .ctx
        .tasks
        .selfcheck
        .oracle(VAULTS, "Kit Vaults")
        .drift_abs_max_bps;
    assert!((10_000..10_100).contains(&drift), "{drift}");
    // The build named less than the program took.
    let named = 40_000_000;
    let now = pays(&spec, named);
    check.authored(
        &built(&spec),
        &routes(&spec, named, now),
        Mode::ExactIn,
        false,
        34,
    );
    trade(&router, &mut spec, 2, 40, amount, |q| q, true);
    slots(&router, 34, 43);
    assert!(wait(&router, |r| counted(r, "wire") == 1));
    assert_eq!(verdict(&router), "red");
    let o = router.ctx.tasks.selfcheck.oracle(VAULTS, "Kit Vaults");
    assert_eq!(o.wire_breaches, 1);
    assert!(
        o.breach
            .as_deref()
            .is_some_and(|b| b.contains("wire +2500 bps")),
        "{o:?}"
    );
    // The wire's kept, what the build named and what the program took; the
    // drift none.
    let kept = router.violations_since(0);
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!((kept[0].axis, kept[0].slot), ("wire", 40));
    assert_eq!((kept[0].quoted, kept[0].real), (named, amount));
    router.stop();
}

/// **Rent declines are counted**: a build asked while the router holds
/// no rate of the rent is refused, counted, and warned of.
#[test]
fn rent_declines_are_counted() {
    let spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    assert!(router.store().rent().is_err(), "no rent was written");
    let ask = dad_search::route::Ask {
        input: coin(),
        output: WRAPPED_SOL_MINT,
        amount: 1_000,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 4,
        venues: dad_search::route::VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: dad_search::guard::Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    };
    let wallet = address("fills wallet");
    let refused = crate::tasks::cold::tests::block_on(router.build(&crate::build::BuildAsk {
        plan: dad_api::Plan::Pair(ask),
        trader: wallet,
        recipient: wallet,
        fee_wallet: None,
        fee_bps: None,
        quoted_fee_bps: None,
        fee_on_input: None,
        pair_fee: None,
        requested: None,
        tip: None,
        priority: Default::default(),
        wrap_sol: true,
        serialize: false,
        slippage_bps: None,
        min_profit: None,
        most: None,
        acknowledged: dad_search::route::Flags::NONE,
        user_accounts: Vec::new(),
        limits: dad_search::guard::Limits::DEFAULT,
        jit_routing: None,
    }));
    assert!(refused.is_err());
    assert_eq!(total(&router, "selfcheck_rent_declines_total"), 1);
    assert!(wait(&router, |r| !warned(
        &r.ready(),
        Warning::RentDeclines
    )
    .is_empty()));
    router.stop();
}

/// **A trade a provider decoded** is judged as a decoder's fill is: on
/// the state its transaction found, counted by its source.
#[test]
fn a_trade_a_provider_decoded_is_judged() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    let amount = 50_000_000;
    let out = trade(&router, &mut spec, 1, 30, amount, |q| q, false);
    slots(&router, 24, 33);
    let mut sig = [0u8; 8];
    sig.copy_from_slice(&signature(1)[..8]);
    let fill = dad_selfcheck::Fill {
        source: dad_selfcheck::Source::Provider,
        pool: spec.key,
        input: coin(),
        amount_in: amount,
        output: WRAPPED_SOL_MINT,
        amount_out: out,
        side: Some(Mode::ExactIn),
        unquoted: None,
        may_stop: false,
    };
    assert!(wait(&router, |r| r.store().head() >= 32));
    router.provided(dad_selfcheck::Provided {
        slot: 30,
        signature: sig,
        venue: KIT_VAULTS.info().id,
        fill,
        legs_on_pool: 1,
    });
    assert!(wait(&router, |r| counted(r, "exact") == 1));
    let mut s = Series("selfcheck_fill_sources_total".to_string(), BTreeMap::new());
    router.report(&mut s);
    let key = vec![
        ("venue".to_string(), KIT_VAULTS.info().name.to_string()),
        ("source".to_string(), "provider".to_string()),
    ];
    assert_eq!(s.1.get(&key), Some(&1));
    router.stop();
}

/// **A launch curve no request opened is opened from its trade's coin**:
/// the feed writes a kit curve, which names no coin and the index does
/// not open, and the router does not hold the coin's mint. Its first
/// trade is not judged (no state before kept): the coin is looked at as a
/// request would, and what that asks read from the node; at the next, the
/// look opens the curve; the next finds a state no transaction published;
/// and the one after a proven state before (and no fill: the curve's SOL
/// side moves lamports, which no balance says).
///
/// Red where the coin is not looked at, or what it asks is not read:
/// every trade `not_kept`.
#[test]
fn a_curve_no_request_opened_is_opened_from_its_trades_coin() {
    let spec = spec(30);
    let coin = address("fills curve coin");
    let mut node = Chain::new();
    node.put(coin, Mint::spl(6).account());
    let router = router_with(kit(), &spec, &node, |_| {});
    let states = curve_states(coin);
    let name = dad_testkit::KIT_CURVE.info().name;
    let looked = |r: &Router| {
        ["not_kept", "unproven", "first", "no_fill"]
            .iter()
            .map(|o| counted_of(r, name, o))
            .sum::<i64>()
    };
    for n in 1..=5u32 {
        curve_trade(&router, &states, n);
        assert!(
            wait(&router, |r| looked(r) == i64::from(n)),
            "trade {n}: {}",
            looked(&router)
        );
    }
    assert!(
        counted_of(&router, name, "not_kept") <= 2,
        "{}",
        counted_of(&router, name, "not_kept")
    );
    assert!(
        counted_of(&router, name, "no_fill") >= 1,
        "no state before found"
    );
    assert!(total(&router, "selfcheck_opened_total") >= 1);
    router.stop();
}

/// **What a trade's look reads from a node behind the feed is no
/// absence**: as the test before, a kit curve no request opened, its
/// coin's mint not held; its first trade comes past the node's slot, and
/// the coin's mint is not on the node's chain (made since). The look
/// asks for the mint, which the node answers `null` below the head the
/// look saw: not handed over, never held absent.
///
/// Red (what the look asks handed over whatever its slot): the mint held
/// absent at the node's slot.
#[test]
fn what_a_trades_look_reads_from_a_node_behind_the_feed_is_no_absence() {
    let spec = spec(30);
    let coin = address("fills lagging curve coin");
    let router = router_with(kit(), &spec, &Chain::new(), |_| {});
    let states = curve_states(coin);
    let name = dad_testkit::KIT_CURVE.info().name;
    // The head past the node, no hole: slots with no parent said.
    let past = crate::tasks::cold::tests::NODE_SLOT + 10;
    {
        let mut queue = router.ctx.queue.lock().unwrap();
        for slot in past..=past + 4 {
            for status in [SlotStatus::Processed, SlotStatus::Confirmed] {
                let _ = dad_source::Sink::push(
                    &mut *queue,
                    Event::Slot(SlotSeen {
                        slot,
                        parent: None,
                        status,
                    }),
                );
            }
        }
    }
    assert!(
        wait(&router, |r| r.store().head() >= past + 4
            && r.store().coverage().covered_since < past),
        "the head, no hole: {:?}",
        router.store().coverage()
    );
    curve_trade_at(&router, &states, 1, past + 10);
    assert!(
        wait(&router, |r| counted_of(r, name, "not_kept") == 1),
        "the trade looked at"
    );
    let began = std::time::Instant::now();
    while began.elapsed() < std::time::Duration::from_secs(2) {
        let got = router.store().get(&coin);
        assert!(!matches!(got, Got::Absent(_)), "no absence: {got:?}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    router.stop();
}

/// The kit's curve of `coin`, new, then after each of five buys of a
/// tenth of a SOL.
fn curve_states(coin: Address) -> Vec<dad_testkit::curve::CurveSpec> {
    let mut states = vec![dad_testkit::curve::CurveSpec::new(coin)];
    for _ in 0..5 {
        let last = *states.last().unwrap();
        let after = last
            .state
            .swap(dad_venue::Direction::Buy, 100_000_000, Mode::ExactIn)
            .expect("buys")
            .after;
        states.push(dad_testkit::curve::CurveSpec {
            coin: last.coin,
            state: after,
        });
    }
    states
}

/// **The `n`-th buy of [`curve_states`]' curve**, at the slot ten times
/// `n` past the tenth: the curve's write named by its signature, the
/// transaction with the payer's balance of the coin, and the slots
/// around it confirmed.
fn curve_trade(router: &Router, states: &[dad_testkit::curve::CurveSpec], n: u32) {
    curve_trade_at(router, states, n, 10 + 10 * u64::from(n));
}

/// [`curve_trade`]'s `n`-th buy, at `slot`.
fn curve_trade_at(router: &Router, states: &[dad_testkit::curve::CurveSpec], n: u32, slot: u64) {
    let curve = states[0];
    let mut cause = [0u8; 8];
    cause.copy_from_slice(&signature(n)[..8]);
    let account = states[n as usize].account();
    let write = AccountWrite {
        key: curve.key(),
        owner: account.owner,
        lamports: account.lamports,
        data: account.data,
        slot,
        order: WriteOrder::UNKNOWN,
        cause: Some(cause),
    };
    let tx = TxSeen {
        signature: signature(n),
        slot,
        index: 0,
        ok: true,
        keys: vec![payer(), dad_testkit::curve::PROGRAM, curve.key()],
        writable: vec![true, false, true],
        signers: None,
        instructions: vec![IxSeen {
            program: 1,
            accounts: vec![0, 2],
            data: vec![0, 1, 0, 0, 0, 0, 0, 0, 0],
            outer: 0,
            inner: None,
            stack_height: Some(1),
        }],
        balances: vec![BalanceWrite {
            account: address("fills payer's coin"),
            mint: curve.coin,
            wallet: payer(),
            token_program: TOKEN_PROGRAM,
            amount: u64::from(n) + 1,
            before: Some(u64::from(n)),
            slot,
            tx_index: 0,
        }],
    };
    {
        let mut queue = router.ctx.queue.lock().unwrap();
        let _ = dad_source::Sink::push(&mut *queue, Event::Account(write));
        let _ = dad_source::Sink::push(&mut *queue, Event::Transaction(tx));
    }
    slots(router, slot - 6, slot + 3);
}

/// The fills of the venue `venue` counted with `outcome`.
fn counted_of(router: &Router, venue: &str, outcome: &str) -> i64 {
    let mut s = Series("selfcheck_fills_total".to_string(), BTreeMap::new());
    router.report(&mut s);
    let key = vec![
        ("venue".to_string(), venue.to_string()),
        ("outcome".to_string(), outcome.to_string()),
    ];
    s.1.get(&key).copied().unwrap_or(0)
}

/// A made-up decoder of the kit's vaults' program that dies on every
/// call it is handed.
struct Dies;

static DIES: Identity = Identity {
    name: "Dies",
    label: "Dies",
    aliases: &[],
    programs: &[dad_testkit::vaults::PROGRAM],
    kind: Kind::Venue,
    never_traders: &[],
};

impl Decode for Dies {
    fn identity(&self) -> &'static Identity {
        &DIES
    }

    fn decode(&self, _: CallAt, _: &Cx<'_>, _: &mut Records) -> Result<(), Undecoded> {
        panic!("a decoder that dies");
    }
}

static DIES_DECODER: Dies = Dies;

/// Set in the process a test starts of itself: that process runs the
/// check to its death.
const CHILD: &str = "DAD_SELFCHECK_DIES_CHILD";

/// **A dead consumer stops the process**: in a process of its own, a
/// router whose check's own loop dies (a test's switch); the process ends
/// in an abort, not in an exit, within the wait.
///
/// Red where the thread's death is let be: the process lives on and
/// exits as a passed test.
#[test]
fn a_dead_check_stops_the_process() {
    if std::env::var_os(CHILD).is_some() {
        return;
    }
    let exe = std::env::current_exe().expect("the test binary");
    let status = std::process::Command::new(exe)
        .args([
            "--exact",
            "tasks::selfcheck::fills::tests::the_check_dies_in_this_process",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("runs");
    let said = String::from_utf8_lossy(&status.stderr);
    assert!(!status.status.success(), "the process lived on: {said}");
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.status.signal(), Some(6), "not an abort: {said}");
    }
    assert!(said.contains("the check's own loop dies"), "{said}");
    assert!(said.contains("the self-check's thread died"), "{said}");
}

/// The process [`a_dead_check_stops_the_process`] starts: the check's
/// loop told to die, then a wait the abort cuts short.
#[test]
fn the_check_dies_in_this_process() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    crate::tasks::selfcheck::DIE.store(true, std::sync::atomic::Ordering::Relaxed);
    std::thread::sleep(std::time::Duration::from_secs(20));
    router.stop();
}

/// **A module's decoder that panics on a trade does not stop the
/// router**: each trade it panics on is counted (`panicked`), the venue's
/// verdict not moved, and the check runs on to the next.
///
/// Red where a decoder's panic is let through: the process aborts.
#[test]
fn a_decoder_that_panics_is_counted_and_the_router_runs_on() {
    let mut spec = spec(30);
    let modules = vec![
        Module::new(&dad_testkit::KIT_CURVE),
        Module::new(&KIT_VAULTS).decoder(&DIES_DECODER),
        Module::new(&dad_testkit::KIT_WALK),
    ];
    let router = router_of(modules, &spec, |_| {});
    trade(&router, &mut spec, 0, 20, 1_000_000, |q| q, true);
    slots(&router, 14, 23);
    assert!(wait(&router, |r| counted(r, "panicked") == 1));
    trade(&router, &mut spec, 1, 30, 1_000_000, |q| q - q / 100, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "panicked") == 2));
    assert_eq!(verdict(&router), "nodata");
    assert!(router.ready().red_pass.is_empty());
    router.stop();
}

/// A decoder that does not read its venue's program stops the start.
#[test]
fn a_decoder_of_another_program_stops_the_start() {
    let modules = vec![
        Module::new(&dad_testkit::KIT_CURVE).decoder(&DIES_DECODER),
        Module::new(&KIT_VAULTS),
    ];
    let started = begin(
        modules,
        Settings::default(),
        Vec::new(),
        Arc::new(crate::tasks::selfcheck::tests::Node::of(Chain::new())),
        None,
        Extras::default(),
        Inside::default(),
    );
    let Err(e) = started else {
        panic!("started");
    };
    assert!(
        e.to_string()
            .contains("does not read the program of KitCurve"),
        "{e}"
    );
}

/// **A pinned plan through a red venue is refused** as `venue_red`, with
/// the bar it passed as `/venues` says it; through a green one, built.
///
/// Red where a plan pinned through a red venue is let through.
#[test]
fn a_pinned_plan_through_a_red_venue_is_refused_as_red() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    let pool = spec.key;
    let plan = |venue| dad_api::PinnedRoutes {
        input: coin(),
        output: WRAPPED_SOL_MINT,
        mode: Mode::ExactIn,
        amount_in: 10,
        amount_out: 9,
        slippage_bps: 50,
        min_profit: None,
        routes: vec![dad_api::PinnedRoute {
            steps: vec![dad_api::PinnedStep {
                pool,
                venue,
                input: coin(),
                output: WRAPPED_SOL_MINT,
                amount_in: 10,
                amount_out: 9,
                walk_steps: None,
            }],
            share_bps: 10_000,
        }],
        fee: None,
        requested: None,
        quote_id: None,
    };
    let through = plan(KIT_VAULTS.info().id);
    assert_eq!(router.pinned_through(&through), Ok(()));
    warm(&router, &mut spec);
    trade(&router, &mut spec, 1, 30, 50_000_000, |q| q - q / 100, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| verdict(r) == "red"));
    let breach = router
        .ctx
        .tasks
        .selfcheck
        .oracle(VAULTS, "Kit Vaults")
        .breach
        .expect("a breach");
    assert_eq!(
        router.pinned_through(&through),
        Err((dad_api::Code::VenueRed, breach.clone()))
    );
    assert!(breach.starts_with("Kit Vaults: model +"), "{breach}");
    assert_eq!(
        router.pinned_through(&plan(dad_testkit::KIT_WALK.info().id)),
        Ok(())
    );
    router.stop();
}

/// A request of `input` for `output`, one hop.
fn asked(input: Address, output: Address) -> dad_search::route::Ask {
    dad_search::route::Ask {
        input,
        output,
        amount: 1_000_000,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 1,
        venues: dad_search::route::VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: dad_search::guard::Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    }
}

/// **A starving red venue is readmitted by the requests its hold cost**:
/// requests refused for another reason (a mint no pool trades), or that
/// left the red venue out of their own venues, pay nothing; eight of the
/// coin the red pool trades, refused as the hold took their one
/// candidate, put the venue on probation and back in routes at once.
///
/// Red where every refusal is counted (readmitted by the others), or
/// where the hold is not refreshed after the readmission (held out on
/// probation).
#[test]
fn a_red_venue_is_readmitted_by_the_requests_its_hold_cost() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    let pays = trade(&router, &mut spec, 1, 30, 50_000_000, |q| q - q / 100, true);
    assert!(pays > 0);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| verdict(r) == "red"));
    assert!(held_out(&router));
    let mut s = dad_search::route::Scratch::new();
    let others = asked(USD, WRAPPED_SOL_MINT);
    let not_asked = dad_search::route::Ask {
        venues: dad_search::route::VenueSet::ALL
            .without(dad_search::market::VenueIx(VAULTS as u16)),
        ..asked(coin(), WRAPPED_SOL_MINT)
    };
    for _ in 0..3 * dad_selfcheck::verdict::READMIT_REFUSED {
        assert!(router.quote(&others, &mut s).is_err());
        assert!(matches!(
            router.quote(&not_asked, &mut s),
            Err(dad_search::route::NoAnswer::FilteredOut)
        ));
    }
    assert_eq!(verdict(&router), "red", "readmitted by others' refusals");
    assert!(held_out(&router));
    let ours = asked(coin(), WRAPPED_SOL_MINT);
    for n in 0..dad_selfcheck::verdict::READMIT_REFUSED {
        let answer = router.quote(&ours, &mut s);
        assert!(
            matches!(answer, Err(dad_search::route::NoAnswer::FilteredOut)),
            "request {n}: {:?}",
            answer.map(|a| a.routes.len())
        );
    }
    assert_eq!(verdict(&router), "probation");
    assert!(!held_out(&router), "held out on probation");
    // The pool priced again (the kit has no config of the router to
    // build on), not filtered out.
    let back = router.quote(&ours, &mut s);
    assert!(
        !matches!(back, Err(dad_search::route::NoAnswer::FilteredOut)),
        "back in routes: {:?}",
        back.err()
    );
    router.stop();
}

/// The answer to a request of the pool's coin, in one word.
fn told_of(router: &Router, venues: dad_search::route::VenueSet) -> &'static str {
    use dad_search::route::{Ask, NoAnswer, Scratch};
    let ask = Ask {
        venues,
        ..asked(coin(), WRAPPED_SOL_MINT)
    };
    match router.quote(&ask, &mut Scratch::new()) {
        Err(NoAnswer::Gated) => "stale",
        Err(NoAnswer::FilteredOut) => "filtered_out",
        // The kit has no config of the router to build on.
        _ => "priced",
    }
}

/// Every venue, and every one but the pool's.
const ALL: dad_search::route::VenueSet = dad_search::route::VenueSet::ALL;
const OTHERS: dad_search::route::VenueSet = ALL.without(dad_search::market::VenueIx(VAULTS as u16));

/// A router of the pool, warm, on a feed that lost the write of the slot 31
/// that made its fee 60 and has not said so: `spec` as the chain has it.
fn losing() -> (Router, Arc<Node>, VaultsSpec) {
    let mut spec = spec(30);
    let (router, node) = router_and_node(kit(), &spec, &Chain::new(), Extras::default(), |_| {});
    warm(&router, &mut spec);
    node.fail(true);
    (router, node, spec.fee(60))
}

/// The node answers again, as the chain is at `slot`, and the hole is
/// repaired.
fn repaired(router: &Router, node: &Node, spec: &VaultsSpec, slot: u64) {
    node.at(slot, chain_of(spec));
    node.fail(false);
    assert!(wait(router, |r| !r.store().coverage().repairing()));
}

/// Waits for the verdict `word`, or says what it is.
fn turns(router: &Router, word: &str) {
    let is = wait(router, |r| verdict(r) == word);
    assert!(is, "{} and not {word}", verdict(router));
}

/// [`losing`], the venue red on a trade of the slot 32, before which the
/// feed lost a write, let back by the requests its hold cost, and the hole
/// told after them, its repair unable to end: out again, for the hole.
fn red_of_a_hole() -> (Router, Arc<Node>, VaultsSpec) {
    let (router, node, mut spec) = losing();
    trade(&router, &mut spec, 1, 32, 50_000_000, |q| q, true);
    slots(&router, 24, 35);
    turns(&router, "red");
    for _ in 0..dad_selfcheck::verdict::READMIT_REFUSED {
        told_of(&router, ALL);
    }
    turns(&router, "probation");
    announced(&router, 31, 31);
    assert!(wait(&router, |r| told_of(r, ALL) == "stale"));
    (router, node, spec)
}

/// **A sound venue a hole turned red comes back once a fill shows it
/// right**: red on a state that lacked a write the feed lost, and had not
/// said, a request that lost its candidate to that is told to ask again; one
/// whose own venues leave the pool out is told what it was. The repair alone
/// brings nothing back. The first fill judged after it, on a state that is
/// whole, does, with no restart. Short on such a state, it is red as any.
///
/// Red (let back when the hole is repaired): on probation, and priced, with
/// nothing to show for it.
#[test]
fn a_venue_red_for_a_hole_is_back_once_a_fill_shows_it_right() {
    let (router, node, mut spec) = red_of_a_hole();
    assert_eq!(told_of(&router, OTHERS), "filtered_out");
    repaired(&router, &node, &spec, 38);
    slots(&router, 36, 39);
    router.ctx.tasks.selfcheck.accuracy.holes(&router.ctx);
    assert_eq!(
        (verdict(&router).as_str(), told_of(&router, ALL)),
        ("red", "stale")
    );

    // The first after the repair is on a state no transaction published.
    trade(&router, &mut spec, 2, 40, 50_000_000, |q| q, true);
    slots(&router, 40, 45);
    assert!(wait(&router, |r| counted(r, "unproven") == 2));
    assert_eq!(
        (verdict(&router).as_str(), told_of(&router, ALL)),
        ("red", "stale")
    );

    trade(&router, &mut spec, 3, 47, 50_000_000, |q| q, true);
    slots(&router, 46, 55);
    turns(&router, "probation");
    assert_eq!(told_of(&router, ALL), "priced");
    trade(&router, &mut spec, 4, 57, 50_000_000, |q| q - q / 100, true);
    slots(&router, 56, 65);
    turns(&router, "red");
    assert_eq!(told_of(&router, ALL), "filtered_out");
    router.stop();
}

/// **A fill short on a whole state is the module's, though a hole is being
/// repaired**: of a slot after the hole, every account it was priced on
/// written since. The venue is out as any red one, told `filtered_out`, and
/// the end of the repair changes nothing.
///
/// Red (what is judged in a repair taken for the hole's): `stale`, then back
/// on probation and priced.
#[test]
fn a_fill_short_on_a_whole_state_is_red_through_a_repair() {
    let mut spec = spec(30);
    let (router, node) = router_and_node(kit(), &spec, &Chain::new(), Extras::default(), |_| {});
    warm(&router, &mut spec);
    node.fail(true);
    announced(&router, 30, 30);
    assert!(wait(&router, |r| r.store().coverage().repairing()));
    trade_moving_fee(&router, &mut spec, 1, 32, 31);
    trade(&router, &mut spec, 2, 33, 50_000_000, |q| q - q / 100, true);
    slots(&router, 24, 40);
    turns(&router, "red");
    assert!(router.store().coverage().repairing());
    assert_eq!(told_of(&router, ALL), "filtered_out");
    repaired(&router, &node, &spec, 41);
    slots(&router, 41, 60);
    assert!(wait(&router, |r| r.store().head() == 60));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(
        (verdict(&router).as_str(), told_of(&router, ALL)),
        ("red", "filtered_out")
    );
    router.stop();
}

/// **A state written past a hole lacks none of it, however late the hole is
/// told**: every account written at the slot 32, a fill short at 33, and then
/// the hole that ended at 31. The red is the module's through the repair and
/// after it, and trades it gets right bring nothing back.
///
/// Red (the trade's slot looked at, not its state's): `stale`, and on
/// probation at the first of them.
#[test]
fn a_fill_short_on_a_state_written_past_a_hole_told_late_is_red() {
    let mut spec = spec(30);
    let (router, node) = router_and_node(kit(), &spec, &Chain::new(), Extras::default(), |_| {});
    warm(&router, &mut spec);
    node.fail(true);
    trade_moving_fee(&router, &mut spec, 1, 32, 31);
    trade(&router, &mut spec, 2, 33, 50_000_000, |q| q - q / 100, true);
    slots(&router, 24, 36);
    turns(&router, "red");
    announced(&router, 31, 31);
    assert!(wait(&router, |r| r.store().coverage().repairing()));
    let stands = |router: &Router| {
        router.ctx.tasks.selfcheck.accuracy.holes(&router.ctx);
        let said = (verdict(router), told_of(router, ALL));
        assert_eq!((said.0.as_str(), said.1), ("red", "filtered_out"));
    };
    stands(&router);
    repaired(&router, &node, &spec, 38);
    stands(&router);
    let exact = counted(&router, "exact");
    for (n, slot) in [(3, 40), (4, 41), (5, 42)] {
        trade(&router, &mut spec, n, slot, 50_000_000, |q| q, true);
    }
    slots(&router, 37, 50);
    assert!(wait(&router, |r| counted(r, "exact") > exact));
    stands(&router);
    router.stop();
}

/// The pool of the slot 24, its vaults written again at 32 and a fill at 33
/// past the bar, then the hole told that ended at 31: `lost`, the pool's fee
/// moved in it, else the fill was short. Red, and `stale` until it is
/// repaired.
fn red_on_an_older_account(lost: bool) -> (Router, Arc<Node>, VaultsSpec) {
    let mut spec = spec(30);
    let (router, node) = router_and_node(kit(), &spec, &Chain::new(), Extras::default(), |_| {});
    warm(&router, &mut spec);
    node.fail(true);
    trade_moving_fee(&router, &mut spec, 1, 24, 31);
    if lost {
        spec = spec.fee(60);
    }
    let short = u64::from(!lost);
    trade(&router, &mut spec, 2, 32, 50_000_000, |q| q, true);
    trade(
        &router,
        &mut spec,
        3,
        33,
        50_000_000,
        |q| q - short * (q / 100),
        true,
    );
    slots(&router, 24, 36);
    turns(&router, "red");
    announced(&router, 31, 31);
    assert!(wait(&router, |r| told_of(r, ALL) == "stale"));
    (router, node, spec)
}

/// **One account of the state written before the hole is enough for the
/// doubt, and its repair ends it**: the pool's own account is older than the
/// hole, its vaults are not. Where the hole lost a write of it the red is the
/// hole's, and a trade that shows the module right lifts it. Where the
/// account is read again as it was, nothing was lost: the red is the
/// module's, and trades it gets right bring nothing back.
///
/// Red (the account's slot alone looked at): on probation both ways.
#[test]
fn an_account_older_than_a_hole_is_doubted_until_it_is_read_again() {
    for lost in [true, false] {
        let (router, node, mut spec) = red_on_an_older_account(lost);
        repaired(&router, &node, &spec, 38);
        let word = if lost { "stale" } else { "filtered_out" };
        assert!(wait(&router, |r| told_of(r, ALL) == word), "{word}");
        let exact = counted(&router, "exact");
        for (n, slot) in [(4, 40), (5, 41), (6, 42)] {
            trade(&router, &mut spec, n, slot, 50_000_000, |q| q, true);
        }
        slots(&router, 37, 50);
        assert!(wait(&router, |r| counted(r, "exact") >= exact + 2));
        turns(&router, if lost { "probation" } else { "red" });
        router.stop();
    }
}

/// **An account that moved since is not known to be as it was**: every
/// account of the state older than the hole, and the fill short. The vaults
/// it moved are not what it was judged on, whatever the hole lost: the red
/// stays the hole's.
#[test]
fn a_state_all_older_than_a_hole_stays_the_holes() {
    let mut spec = spec(30);
    let (router, node) = router_and_node(kit(), &spec, &Chain::new(), Extras::default(), |_| {});
    warm(&router, &mut spec);
    node.fail(true);
    trade_moving_fee(&router, &mut spec, 1, 24, 31);
    trade(&router, &mut spec, 2, 33, 50_000_000, |q| q - q / 100, true);
    slots(&router, 24, 36);
    turns(&router, "red");
    announced(&router, 31, 31);
    assert!(wait(&router, |r| told_of(r, ALL) == "stale"));
    repaired(&router, &node, &spec, 38);
    trade(&router, &mut spec, 3, 40, 50_000_000, |q| q, true);
    trade(&router, &mut spec, 4, 41, 50_000_000, |q| q, true);
    slots(&router, 37, 50);
    turns(&router, "probation");
    router.stop();
}

/// **A hole and a wrong module on one venue: the module's red stands.** Red
/// for a hole first, then short on a whole state: it is told `filtered_out`
/// from there. Red for the module first, a hole told since that lost a write
/// before another short fill takes nothing from it.
#[test]
fn a_wrong_module_stays_out_whatever_a_hole_adds() {
    let (router, node, mut spec) = red_of_a_hole();
    repaired(&router, &node, &spec, 38);
    trade(&router, &mut spec, 2, 40, 50_000_000, |q| q, true);
    trade(&router, &mut spec, 3, 41, 50_000_000, |q| q - q / 100, true);
    slots(&router, 36, 50);
    assert!(wait(&router, |r| told_of(r, ALL) == "filtered_out"));
    assert_eq!(verdict(&router), "red");
    router.stop();

    let mut spec = self::spec(30);
    let (router, node) = router_and_node(kit(), &spec, &Chain::new(), Extras::default(), |_| {});
    warm(&router, &mut spec);
    trade(&router, &mut spec, 1, 24, 50_000_000, |q| q - q / 100, true);
    slots(&router, 24, 29);
    turns(&router, "red");
    node.fail(true);
    spec = spec.fee(60);
    trade(&router, &mut spec, 2, 32, 50_000_000, |q| q, true);
    slots(&router, 30, 35);
    assert!(wait(&router, |r| counted(r, "breach") == 2));
    announced(&router, 31, 31);
    assert!(wait(&router, |r| r.store().coverage().repairing()));
    assert_eq!(told_of(&router, ALL), "filtered_out");
    repaired(&router, &node, &spec, 38);
    assert_eq!(
        (verdict(&router).as_str(), told_of(&router, ALL)),
        ("red", "filtered_out")
    );
    router.stop();
}

/// **Requests do not let back a venue a hole turned red, until it is plain
/// that no trade will show it right**: each is told to ask again, however
/// many, through the repair and for [`QUIET`](super::QUIET) slots after it.
/// Past them the venue is let back as any red one nobody trades.
///
/// Red (let back by the requests its hold cost): on probation in the repair.
#[test]
fn a_venue_red_for_a_hole_waits_for_a_trade_and_not_for_ever() {
    let (router, node, spec) = red_of_a_hole();
    let many = 4 * dad_selfcheck::verdict::READMIT_REFUSED;
    let all_stale = || (0..many).all(|_| told_of(&router, ALL) == "stale");
    assert!(all_stale());
    repaired(&router, &node, &spec, 38);
    slots(&router, 36, 40 + super::QUIET / 2);
    assert!(wait(&router, |r| r.store().head() == 40 + super::QUIET / 2));
    assert!(all_stale());
    assert_eq!(verdict(&router), "red");

    slots(&router, 41 + super::QUIET / 2, 45 + super::QUIET);
    assert!(wait(&router, |r| told_of(r, ALL) != "stale"));
    assert!(wait(&router, |r| told_of(r, ALL) == "priced"));
    assert_eq!(verdict(&router), "probation");
    router.stop();
}

/// **A hole told between a trade and its look is a hole of its state**: the
/// feed lost a write of the slot 31 and says so after the trades of 32 and
/// 33, the second on a state published past the hole's end. Neither is
/// judged; a trade on the pool read again is.
///
/// Red (the holes known at the boundary alone): the second past the bar.
#[test]
fn a_hole_told_after_a_trade_and_before_its_look_leaves_it_unjudged() {
    let (router, node, mut spec) = losing();
    trade(&router, &mut spec, 1, 32, 50_000_000, |q| q, true);
    trade(&router, &mut spec, 2, 33, 50_000_000, |q| q, true);
    announced(&router, 31, 31);
    slots(&router, 24, 40);
    assert!(wait(&router, |r| counted(r, "other_writer") == 2
        || counted(r, "breach") > 0));
    assert_eq!(counted(&router, "breach"), 0, "{}", verdict(&router));
    repaired(&router, &node, &spec, 41);
    trade(&router, &mut spec, 3, 43, 50_000_000, |q| q, true);
    trade(&router, &mut spec, 4, 44, 50_000_000, |q| q, true);
    slots(&router, 41, 50);
    turns(&router, "green");
    router.stop();
}

/// **What the node answers in the last slot of a hole may lack its last
/// writes**, which the feed lost: it is read again past it. The pool's fee is
/// moved in that slot, and no trade writes the pool's account; the node
/// answers from the middle of the slot, then as the chain went on. However
/// the hole was found, no trade after it is past the bar.
///
/// Red (an answer of that slot taken for whole): the fee held is the old one
/// until a restart, each trade past the bar, the venue red again however
/// often it is let back.
#[test]
fn a_state_read_in_the_last_slot_of_a_hole_is_read_again() {
    for cause in [
        dad_source::GapCause::Announced,
        dad_source::GapCause::ParentMissing,
    ] {
        let (router, node, mut spec) = losing();
        slots(&router, 24, 30);
        assert!(wait(&router, |r| r.store().head() == 30));
        node.at(31, chain_of(&spec.fee(30)));
        node.fail(false);
        let asked = node.asked_of(&spec.key);
        let gap = dad_source::Gap {
            last: 30,
            resume: 31,
            cause,
        };
        let _ = dad_source::Sink::push(&mut *router.ctx.queue.lock().unwrap(), Event::Gap(gap));
        slots(&router, 31, 34);
        assert!(wait(&router, |_| node.asked_of(&spec.key) > asked));
        repaired(&router, &node, &spec, 35);
        for n in 1..=4 {
            let slot = 35 + u64::from(n);
            trade(&router, &mut spec, n, slot, 50_000_000, |q| q, true);
        }
        slots(&router, 35, 50);
        let judged = |r: &Router| counted(r, "exact") + counted(r, "breach");
        assert!(wait(&router, |r| judged(r) == 3), "{cause:?}");
        assert_eq!(counted(&router, "breach"), 0, "{cause:?}");
        assert_eq!(verdict(&router), "green");
        router.stop();
    }
}

/// **A fill is judged only on the chain the cluster kept**: a trade in a
/// confirmed slot on a state a confirmed slot published is judged; one in
/// a slot the feed said dead is not (`unconfirmed`), nor one on the state
/// that dead slot published, nor one in a slot the feed never said
/// confirmed, once the head is far past it.
///
/// Red where a fill of a dead slot, or on its state, is judged: a breach.
#[test]
fn a_fill_of_a_slot_not_confirmed_is_not_judged() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    trade(&router, &mut spec, 1, 30, 50_000_000, |q| q, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "exact") == 1));
    // Short of the quote from here: judged, each a breach.
    let short = |q: u64| q - q / 100;
    trade(&router, &mut spec, 2, 40, 50_000_000, short, true);
    slots(&router, 34, 39);
    slots_marked(&router, 40, 40, SlotStatus::Dead);
    slots(&router, 41, 43);
    assert!(wait(&router, |r| counted(r, "unconfirmed") == 1));
    trade(&router, &mut spec, 3, 50, 50_000_000, short, true);
    slots(&router, 44, 53);
    assert!(wait(&router, |r| counted(r, "unconfirmed") == 2));
    // A slot the feed says processed and nothing more.
    trade(&router, &mut spec, 4, 60, 50_000_000, short, true);
    slots(&router, 54, 59);
    slots_marked(
        &router,
        60,
        60 + super::CONFIRM_SLOTS,
        SlotStatus::Processed,
    );
    assert!(wait(&router, |r| counted(r, "unconfirmed") == 3));
    assert_eq!(counted(&router, "breach"), 0);
    assert_eq!(verdict(&router), "green");
    router.stop();
}

/// A pool of the kit's vaults whose quote first does `then`.
struct Odd<'a> {
    inner: &'a dyn dad_venue::Pool,
    then: fn(&Query<'_>),
}

impl dad_venue::Pool for Odd<'_> {
    fn info(&self) -> &'static dad_venue::Info {
        self.inner.info()
    }

    fn key(&self) -> Address {
        self.inner.key()
    }

    fn pair(&self) -> dad_venue::Pair {
        self.inner.pair()
    }

    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.inner.reads(input, walk, accounts)
    }

    fn quote(&self, q: &Query<'_>) -> Result<dad_venue::Quoted, dad_venue::Refusal> {
        (self.then)(q);
        self.inner.quote(q)
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, dad_venue::Refusal> {
        self.inner.at_spot(q)
    }

    fn leg(
        &self,
        req: &dad_venue::LegReq,
        accounts: &dyn Accounts,
        clock: &dad_venue::Clock,
    ) -> Result<dad_venue::Leg, dad_venue::Decline> {
        self.inner.leg(req, accounts, clock)
    }
}

/// **A module the state before does not hold up is not judged**: on the
/// state a proven trade found, a quote that panics is caught and counted
/// (`panicked`), the router running on; one that reads an account the
/// state before does not hold is not judged (`read_outside`); the module
/// as it is judges the fill exact.
///
/// Red where the panic is let through (the test dies), or a read outside
/// the state is let be (judged).
#[test]
fn a_module_that_panics_or_reads_outside_the_state_is_not_judged() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    let amount = 50_000_000;
    let out = trade(&router, &mut spec, 1, 30, amount, |q| q, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "exact") == 1));
    let mut cause = [0u8; 8];
    cause.copy_from_slice(&signature(1)[..8]);
    let before = || {
        router
            .ctx
            .index
            .before(&spec.key, 30, cause)
            .expect("proven")
    };
    let fill = dad_selfcheck::Fill {
        source: dad_selfcheck::Source::Balances,
        pool: spec.key,
        input: coin(),
        amount_in: amount,
        output: WRAPPED_SOL_MINT,
        amount_out: out,
        side: Some(Mode::ExactIn),
        unquoted: None,
        may_stop: false,
    };
    let acc = &router.ctx.tasks.selfcheck.accuracy;
    let b = before();
    let judged = super::judged_on(acc, 30, b.pool(), &b, &fill, None);
    assert!(judged.is_ok_and(|j| j.exact()));
    let b = before();
    let panics = Odd {
        inner: b.pool(),
        then: |_| panic!("a module that dies on a state"),
    };
    assert_eq!(
        super::judged_on(acc, 30, &panics, &b, &fill, None),
        Err(dad_selfcheck::Abstain::Panicked)
    );
    let b = before();
    let outside = Odd {
        inner: b.pool(),
        then: |q| {
            let _ = q.accounts.get(&address("fills outside"));
        },
    };
    assert_eq!(
        super::judged_on(acc, 30, &outside, &b, &fill, None),
        Err(dad_selfcheck::Abstain::Outside)
    );
    // The router runs on, and judges the next.
    trade(&router, &mut spec, 2, 40, amount, |q| q, true);
    slots(&router, 34, 43);
    assert!(wait(&router, |r| counted(r, "exact") == 2));
    router.stop();
}

/// A made-up decoder of the kit's vaults' program: one leg a call, its
/// pool the call's second account, the coin in and wrapped SOL out by
/// the two amounts its data says past the swap's own nine bytes.
struct Halves;

static HALVES: Identity = Identity {
    name: "Halves",
    label: "Halves",
    aliases: &[],
    programs: &[dad_testkit::vaults::PROGRAM],
    kind: Kind::Venue,
    never_traders: &[],
};

impl Decode for Halves {
    fn identity(&self) -> &'static Identity {
        &HALVES
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let data = cx.data(call).ok_or(Undecoded::Layout)?;
        let amount = |at: usize| {
            data.get(9 + at..17 + at)
                .and_then(|b| b.try_into().ok())
                .map(u64::from_le_bytes)
                .ok_or(Undecoded::Layout)
        };
        let side = |mint, atoms| dad_decode::Side {
            mint,
            atoms,
            decimals: None,
            account: None,
        };
        out.leg(dad_decode::Leg {
            at: call,
            program: dad_testkit::vaults::PROGRAM,
            pool: cx.account(call, 1).copied(),
            base: None,
            trader: payer(),
            input: side(coin(), amount(0)?),
            output: side(WRAPPED_SOL_MINT, amount(8)?),
            fees: dad_decode::FeeList::new(),
            reserves_after: None,
        });
        Ok(())
    }
}

static HALVES_DECODER: Halves = Halves;

/// **A pool traded twice in one transaction is not judged** (`twice`):
/// what each leg found is not the one state the transaction found; a
/// pool traded once, by the same decoder, is.
///
/// Red where the first leg is judged: on the state before the whole
/// transaction, its half of the amount is over-quoted.
#[test]
fn a_pool_traded_twice_in_one_transaction_is_not_judged() {
    let mut spec = spec(30);
    let modules = vec![
        Module::new(&dad_testkit::KIT_CURVE),
        Module::new(&KIT_VAULTS).decoder(&HALVES_DECODER),
        Module::new(&dad_testkit::KIT_WALK),
    ];
    let router = router_of(modules, &spec, |_| {});
    let (keys, ixs) = swap_ix(&spec);
    let push_tx = |n: u32, slot: u64, legs: &[(u64, u64)]| {
        let instructions = legs
            .iter()
            .enumerate()
            .map(|(at, (input, output))| {
                let mut data = ixs[0].data.clone();
                data.extend(input.to_le_bytes());
                data.extend(output.to_le_bytes());
                IxSeen {
                    data,
                    outer: at as u16,
                    ..ixs[0].clone()
                }
            })
            .collect();
        let tx = TxSeen {
            signature: signature(n),
            slot,
            index: 0,
            ok: true,
            writable: vec![true; keys.len()],
            signers: None,
            keys: keys.clone(),
            instructions,
            balances: Vec::new(),
        };
        let mut queue = router.ctx.queue.lock().unwrap();
        let _ = dad_source::Sink::push(&mut *queue, Event::Transaction(tx));
    };
    let amount = 50_000_000;
    let out = trade(&router, &mut spec, 0, 20, amount, |q| q, false);
    push_tx(0, 20, &[(amount, out)]);
    slots(&router, 14, 23);
    let all = |r: &Router| {
        let mut s = Series("selfcheck_fills_total".to_string(), BTreeMap::new());
        r.report(&mut s);
        format!("{:?}", s.1)
    };
    assert!(
        wait(&router, |r| counted(r, "unproven") == 1),
        "{}",
        all(&router)
    );
    // Two halves of one trade, each as the program paid it in turn.
    let first = pays(&spec, amount / 2);
    let whole = trade(&router, &mut spec, 1, 30, amount, |q| q, false);
    push_tx(1, 30, &[(amount / 2, first), (amount / 2, whole - first)]);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "twice") == 1));
    let out = trade(&router, &mut spec, 2, 40, amount, |q| q, false);
    push_tx(2, 40, &[(amount, out)]);
    slots(&router, 34, 43);
    assert!(wait(&router, |r| counted(r, "exact") == 1));
    assert_eq!(counted(&router, "breach"), 0);
    router.stop();
}

/// **A swap whose pool its program was also called on in the same
/// transaction is not judged on the net** (`other_call`): the payer
/// swaps, then adds a tenth of each side to the pool by a second call of
/// the pool's program; payer and pool agree on a net the swap did not
/// move alone. Red where the net is judged: a tenth more in for a tenth
/// less out reads far over. A clean trade after is judged exact, and a
/// true breach with no second call is still caught.
#[test]
fn a_swap_beside_a_deposit_on_its_pool_is_not_judged() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    let amount = 50_000_000;
    trade(&router, &mut spec, 0, 20, amount, |q| q, true);
    slots(&router, 14, 23);
    assert!(wait(&router, |r| counted(r, "unproven") == 1));
    // The swap's writes, then the transaction: the swap and a deposit.
    let out = trade(&router, &mut spec, 1, 30, amount, |q| q, false);
    let (keys, mut instructions) = swap_ix(&spec);
    instructions.push(IxSeen {
        data: vec![0x7F],
        outer: 1,
        ..instructions[0].clone()
    });
    let (coin_in, sol_out) = (amount + amount / 10, out - out / 10);
    let balance = |account: Address, wallet: Address, mint, before: u64, after: u64| BalanceWrite {
        account,
        mint,
        wallet,
        token_program: TOKEN_PROGRAM,
        amount: after,
        before: Some(before),
        slot: 30,
        tx_index: 0,
    };
    let tx = TxSeen {
        signature: signature(1),
        slot: 30,
        index: 0,
        ok: true,
        writable: vec![true; keys.len()],
        signers: None,
        keys,
        instructions,
        balances: vec![
            balance(
                address("payer coin"),
                payer(),
                coin(),
                1 << 50,
                (1 << 50) - coin_in,
            ),
            balance(address("payer sol"), payer(), WRAPPED_SOL_MINT, 0, sol_out),
            balance(
                spec.state.base_vault,
                spec.key,
                coin(),
                1 << 40,
                (1 << 40) + coin_in,
            ),
            balance(
                spec.state.quote_vault,
                spec.key,
                WRAPPED_SOL_MINT,
                1 << 40,
                (1 << 40) - sol_out,
            ),
        ],
    };
    {
        let mut queue = router.ctx.queue.lock().unwrap();
        let _ = dad_source::Sink::push(&mut *queue, Event::Transaction(tx));
    }
    slots(&router, 24, 33);
    // Whatever its outcome, the trade is counted once: the wait ends.
    let looked = |r: &Router| {
        let mut s = Series("selfcheck_fills_total".to_string(), BTreeMap::new());
        r.report(&mut s);
        let venue = ("venue".to_string(), KIT_VAULTS.info().name.to_string());
        s.1.iter()
            .filter(|(k, _)| k.contains(&venue))
            .map(|(_, n)| n)
            .sum::<i64>()
    };
    assert!(wait(&router, |r| looked(r) == 2));
    assert_eq!(counted(&router, "other_call"), 1);
    assert_eq!(counted(&router, "breach"), 0);
    assert_ne!(verdict(&router), "red");
    trade(&router, &mut spec, 2, 40, amount, |q| q, true);
    slots(&router, 34, 43);
    assert!(wait(&router, |r| looked(r) == 3));
    assert_eq!(counted(&router, "exact"), 1);
    // Short by 1 %, the swap alone: a breach, and the venue red.
    trade(&router, &mut spec, 3, 50, amount, |q| q - q / 100, true);
    slots(&router, 44, 53);
    assert!(wait(&router, |r| looked(r) == 4));
    assert_eq!(counted(&router, "breach"), 1);
    assert_eq!(verdict(&router), "red");
    router.stop();
}

/// A program that calls the kit's vaults for its own trades.
fn route() -> Address {
    address("fills route program")
}

/// **A swap the module says its quote does not price is not judged**: a
/// call its `SwapCalls` names unquoted is counted `unquoted_call`, and a
/// trade a program it names calls is counted `unquoted_route`, each 1 %
/// short of the quote and the venue left `nodata`; a direct trade of the
/// same short, which the lists do not name, is judged: red. The route's
/// own instruction names the pool and starts as the vaults' exact-out
/// does: it is another program's, and says nothing of the swap.
///
/// Red where a fill the lists mark is judged, or where another program's
/// call is read as the venue's: a breach, red.
#[test]
fn a_swap_the_module_says_it_does_not_price_is_not_judged() {
    const NONE: crate::SwapCalls = crate::SwapCalls {
        exact_in: &[],
        exact_out: &[],
        by_byte: &[],
        named: &[],
        stops: &[],
        unquoted: &[],
        surcharged: &[],
        unquoted_routes: &[],
        partner: None,
        shared: &[],
        waived: &[],
    };
    let short = |q: u64| q - q / 100;
    let kit_with = |calls| {
        vec![
            Module::new(&dad_testkit::KIT_CURVE),
            Module::new(&KIT_VAULTS).swap_calls(calls),
            Module::new(&dad_testkit::KIT_WALK),
        ]
    };
    // The vaults' exact-in swap (its first byte), unquoted.
    let mut spec = spec(30);
    let unquoted = crate::SwapCalls {
        stops: &[],
        unquoted: &[&[0]],
        ..NONE
    };
    let router = router_of(kit_with(unquoted), &spec, |_| {});
    warm(&router, &mut spec);
    trade(&router, &mut spec, 1, 30, 50_000_000, short, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "unquoted_call") == 1));
    assert_eq!(counted(&router, "breach"), 0);
    assert_eq!(verdict(&router), "nodata");
    router.stop();
    // Trades the route program makes, unquoted; the venue's own, judged.
    const ROUTES: &[Address] = &[address("fills route program")];
    let mut spec = self::spec(30);
    let routed = crate::SwapCalls {
        exact_in: &[&[0]],
        exact_out: &[&[1]],
        unquoted_routes: ROUTES,
        partner: None,
        shared: &[],
        waived: &[],
        ..NONE
    };
    let router = router_of(kit_with(routed), &spec, |_| {});
    warm(&router, &mut spec);
    trade_through(
        &router,
        &mut spec,
        1,
        30,
        50_000_000,
        short,
        true,
        Some(route()),
    );
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "unquoted_route") == 1));
    assert_eq!(counted(&router, "breach"), 0);
    assert_eq!(verdict(&router), "nodata");
    trade(&router, &mut spec, 2, 40, 50_000_000, short, true);
    slots(&router, 34, 43);
    assert!(wait(&router, |r| counted(r, "breach") == 1));
    assert_eq!(verdict(&router), "red");
    router.stop();
}

/// **A leg of our own exact-out route built exact-in is judged on the
/// side it was built**, not on the route's: on a pool where an atom of
/// the output is worth a thousand of the input, a small trade the module
/// quotes to the atom, joined to an exact-out build, is exact and the
/// venue green; judged as if its output were pinned, the same fill is
/// past the bar (the module's cost of what it paid falls short of what it
/// took by up to an output atom's worth).
///
/// Red where a build's legs take the route's mode: a breach.
#[test]
fn a_leg_of_an_exact_out_build_is_judged_on_the_side_it_was_built() {
    let mut spec = VaultsSpec::new(
        address("fills pool"),
        coin(),
        WRAPPED_SOL_MINT,
        [1 << 40, 1 << 30],
    )
    .fee(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    let check = &router.ctx.tasks.selfcheck;
    let amount = 60_000;
    let out = pays(&spec, amount);
    assert!((40..80).contains(&out), "a small output: {out}");
    check.authored(
        &built(&spec),
        &routes(&spec, amount, out),
        Mode::ExactOut,
        false,
        25,
    );
    trade(&router, &mut spec, 1, 30, amount, |q| q, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| total(r, "ledger_joined_total") == 1));
    assert!(wait(&router, |r| counted(r, "exact") == 1));
    assert_eq!(counted(&router, "breach"), 0);
    assert_eq!(verdict(&router), "green");
    // The same fill, its output said pinned: past the bar.
    let mut cause = [0u8; 8];
    cause.copy_from_slice(&signature(1)[..8]);
    let before = router
        .ctx
        .index
        .before(&spec.key, 30, cause)
        .expect("proven");
    let pinned = dad_selfcheck::Fill {
        source: dad_selfcheck::Source::Balances,
        pool: spec.key,
        input: coin(),
        amount_in: amount,
        output: WRAPPED_SOL_MINT,
        amount_out: out,
        side: Some(Mode::ExactOut),
        unquoted: None,
        may_stop: false,
    };
    let judged = super::judged_on(&check.accuracy, 30, before.pool(), &before, &pinned, None)
        .expect("judged");
    let (quoted, truth) = judged.compared();
    let bars = dad_selfcheck::bars::Bars::of(dad_venue::Kind::Vaults);
    assert!(
        dad_selfcheck::bars::model_breach(&bars, quoted, truth).is_some(),
        "{judged:?}"
    );
    router.stop();
}

/// **A leg of our own exact-in route is judged on its input**: a fill
/// only its input's side tells from the quote ([`one_sided`]), which no
/// list of the module says the side of, is exact as any trade (judged on
/// the side it matches); joined to an exact-in build that quoted what
/// the module pays for its input, it paid short of that quote: a breach,
/// red.
///
/// Red where a leg of an exact-in build is given no side: exact twice.
#[test]
fn a_leg_of_an_exact_in_build_is_judged_on_its_input() {
    let mut spec = steep();
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    let (amount, out) = one_sided(&spec);
    trade(&router, &mut spec, 1, 30, amount, |_| out, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "exact") == 1));
    assert_eq!(counted(&router, "breach"), 0);
    assert_eq!(verdict(&router), "green");
    // The same fill again, a leg of an exact-in build.
    let (amount, out) = one_sided(&spec);
    router.ctx.tasks.selfcheck.authored(
        &built(&spec),
        &routes(&spec, amount, pays(&spec, amount)),
        Mode::ExactIn,
        false,
        34,
    );
    trade(&router, &mut spec, 2, 40, amount, |_| out, true);
    slots(&router, 34, 43);
    assert!(wait(&router, |r| total(r, "ledger_joined_total") == 1));
    assert!(wait(&router, |r| counted(r, "breach") == 1));
    assert_eq!(counted(&router, "exact"), 1);
    assert_eq!(verdict(&router), "red");
    router.stop();
}

/// **A slot a higher confirmed slot passed by holds no job behind it**:
/// a trade in a slot the feed said processed and no more, a later slot
/// confirmed, is not judged (`unconfirmed`) as soon as the head is past
/// it, not after the most slots a job waits.
///
/// Red where a slot off the kept chain is waited for: no outcome before
/// the head is far past it.
#[test]
fn a_slot_a_higher_confirmed_one_passed_by_holds_no_job() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    trade(&router, &mut spec, 1, 30, 50_000_000, |q| q - q / 100, true);
    slots(&router, 24, 29);
    slots_marked(&router, 30, 30, SlotStatus::Processed);
    slots(&router, 31, 34);
    assert!(wait(&router, |r| counted(r, "unconfirmed") == 1));
    assert!(router.store().head() < 30 + super::CONFIRM_SLOTS);
    assert_eq!(counted(&router, "breach"), 0);
    router.stop();
}

/// **A feed of record that says no slot confirmed is said**: slots
/// streamed processed alone, past [`super::UNCONFIRMED_SLOTS`] of them,
/// and readiness warns `selfcheck_unconfirmed` (no fill is judged), never
/// red; once a slot is said confirmed, the warning goes.
///
/// Red where such a feed goes unsaid.
#[test]
fn a_feed_that_says_no_slot_confirmed_is_warned_of() {
    let spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    let unconfirmed = |r: &Router| warned(&r.ready(), Warning::SelfcheckUnconfirmed);
    assert!(unconfirmed(&router).is_empty());
    let last = 14 + super::UNCONFIRMED_SLOTS;
    slots_marked(&router, 14, last, SlotStatus::Processed);
    assert!(
        wait(&router, |r| !unconfirmed(r).is_empty()),
        "{:?}",
        router.ready().warnings
    );
    let said = unconfirmed(&router);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("no fill is judged"), "{said:?}");
    assert!(router.ready().red_pass.is_empty());
    slots(&router, last + 1, last + 2);
    assert!(wait(&router, |r| unconfirmed(r).is_empty()));
    router.stop();
}

/// **The warning counts the slots the feed streamed, not how far its
/// head is past the last confirmation**: a feed back from an outage says
/// a first slot hundreds past the last it said confirmed, and that is one
/// slot streamed, not a feed that says no confirmation. Streaming on with
/// none said confirmed, it is warned of at [`super::UNCONFIRMED_SLOTS`]
/// slots, a slot said twice counted once, and not after the next
/// confirmation.
///
/// Red where the count is a distance in slots: warned of at the first
/// slot after the outage.
#[test]
fn a_feed_back_from_an_outage_is_not_said_to_confirm_nothing() {
    let mut marks = super::Marks::default();
    for slot in 1..=10 {
        marks.saw(slot, SlotStatus::Processed);
        marks.saw(slot, SlotStatus::Confirmed);
    }
    assert_eq!(marks.unconfirmed(), None);
    let back = 10 + 4 * super::UNCONFIRMED_SLOTS;
    marks.saw(back, SlotStatus::Processed);
    assert_eq!(marks.unconfirmed(), None, "one slot streamed");
    for slot in back + 1..back + super::UNCONFIRMED_SLOTS - 1 {
        marks.saw(slot, SlotStatus::Processed);
        marks.saw(slot, SlotStatus::Processed);
    }
    assert_eq!(marks.unconfirmed(), None, "one slot short");
    marks.saw(back + super::UNCONFIRMED_SLOTS - 1, SlotStatus::Processed);
    assert_eq!(marks.unconfirmed(), Some(super::UNCONFIRMED_SLOTS));
    marks.saw(back, SlotStatus::Confirmed);
    assert_eq!(marks.unconfirmed(), None);
}

/// A venue of the kit whose module panics on the check's thread at one
/// of its calls: what the chain could make a module do there, the serve
/// path untouched.
struct Fragile {
    of: &'static dyn Venue,
    at: At,
}

/// Where a [`Fragile`] module dies.
#[derive(Clone, Copy, PartialEq)]
enum At {
    /// Reading a pool's account, and deriving a pool.
    Reading,
    /// Opening a pool.
    Opening,
    /// Saying the pair of a pool it opened.
    Pair,
    /// Saying what it is and its swaps: its two static getters.
    Getters,
}

fn on_the_check() -> bool {
    std::thread::current().name() == Some("dad-selfcheck")
}

impl Venue for Fragile {
    fn info(&self) -> &'static dad_venue::Info {
        assert!(
            self.at != At::Getters || !on_the_check(),
            "a module that dies saying what it is"
        );
        self.of.info()
    }

    fn derive(&self, mint: &Address) -> Vec<dad_venue::Candidate> {
        assert!(
            self.at != At::Reading || !on_the_check(),
            "a module that dies deriving"
        );
        self.of.derive(mint)
    }

    fn pool_of(&self, role: dad_venue::Role, data: &[u8]) -> Option<Address> {
        self.of.pool_of(role, data)
    }

    fn names(&self, role: dad_venue::Role, data: &[u8]) -> Option<dad_venue::Named> {
        assert!(
            self.at != At::Reading || !on_the_check(),
            "a module that dies reading a pool"
        );
        self.of.names(role, data)
    }

    fn trading(&self, role: dad_venue::Role, data: &[u8]) -> Option<bool> {
        self.of.trading(role, data)
    }

    fn scan(&self, mint: &Address) -> Vec<dad_venue::Scan> {
        self.of.scan(mint)
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        assert!(
            self.at != At::Getters || !on_the_check(),
            "a module that dies saying its swaps"
        );
        self.of.swaps()
    }

    fn open(
        &self,
        at: &dad_venue::Candidate,
        accounts: &dyn Accounts,
    ) -> Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
        assert!(
            self.at != At::Opening || !on_the_check(),
            "a module that dies opening a pool"
        );
        let pool = self.of.open(at, accounts)?;
        Ok(match self.at {
            At::Pair => Arc::new(FragilePool(pool)),
            At::Reading | At::Opening | At::Getters => pool,
        })
    }

    fn row(&self) -> dad_venue::Row {
        self.of.row()
    }
}

/// A pool of a [`Fragile`] module that dies saying its pair on the
/// check's thread.
struct FragilePool(Arc<dyn dad_venue::Pool>);

impl dad_venue::Pool for FragilePool {
    fn info(&self) -> &'static dad_venue::Info {
        self.0.info()
    }

    fn key(&self) -> Address {
        self.0.key()
    }

    fn pair(&self) -> dad_venue::Pair {
        assert!(!on_the_check(), "a module that dies saying a pool's pair");
        self.0.pair()
    }

    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.0.reads(input, walk, accounts)
    }

    fn quote(&self, q: &Query<'_>) -> Result<dad_venue::Quoted, dad_venue::Refusal> {
        self.0.quote(q)
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, dad_venue::Refusal> {
        self.0.at_spot(q)
    }

    fn leg(
        &self,
        req: &dad_venue::LegReq,
        accounts: &dyn Accounts,
        clock: &dad_venue::Clock,
    ) -> Result<dad_venue::Leg, dad_venue::Decline> {
        self.0.leg(req, accounts, clock)
    }
}

static FRAGILE: Fragile = Fragile {
    of: &KIT_VAULTS,
    at: At::Reading,
};

static FRAGILE_PAIR: Fragile = Fragile {
    of: &KIT_VAULTS,
    at: At::Pair,
};

static FRAGILE_OPENING: Fragile = Fragile {
    of: &dad_testkit::KIT_CURVE,
    at: At::Opening,
};

static FRAGILE_GETTERS: Fragile = Fragile {
    of: &KIT_VAULTS,
    at: At::Getters,
};

/// **A module whose two static getters panic on the check's thread does
/// not stop the router, and its fills are judged**: what it is is read
/// once, at the start; what its swaps are is asked in a guard, where a
/// panic counts the instruction as a swap; the trade's routability look,
/// which asks the registry what the venue is, is let go and counted, as
/// any panic of a look.
///
/// Red where the check asks either getter outside a guard (a trade's
/// venue placed, a transaction's swaps counted): the process aborts.
#[test]
fn a_module_whose_getters_panic_on_the_check_is_judged_and_the_router_runs_on() {
    let mut spec = spec(30);
    let modules = vec![
        Module::new(&dad_testkit::KIT_CURVE),
        Module::new(&FRAGILE_GETTERS),
        Module::new(&dad_testkit::KIT_WALK),
    ];
    let router = router_of(modules, &spec, |_| {});
    warm(&router, &mut spec);
    trade(&router, &mut spec, 1, 30, 50_000_000, |q| q, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "exact") == 1));
    trade(&router, &mut spec, 2, 40, 50_000_000, |q| q - q / 100, true);
    slots(&router, 34, 43);
    assert!(wait(&router, |r| counted(r, "breach") == 1));
    assert_eq!(counted(&router, "panicked"), 0);
    assert_eq!(verdict(&router), "red");
    router.stop();
}

/// **A module that panics reading a pool's account, or deriving one, on
/// the check's thread does not stop the router**: the trade's look is let
/// go and its fill counted `panicked`, the venue's verdict not moved, the
/// next trade looked at too.
///
/// Red where either call is let panic: the process aborts.
#[test]
fn a_module_that_panics_reading_a_pool_is_counted_and_the_router_runs_on() {
    let mut spec = spec(30);
    let modules = vec![
        Module::new(&dad_testkit::KIT_CURVE),
        Module::new(&FRAGILE),
        Module::new(&dad_testkit::KIT_WALK),
    ];
    let router = router_of(modules, &spec, |_| {});
    trade(&router, &mut spec, 0, 20, 1_000_000, |q| q, true);
    slots(&router, 14, 23);
    assert!(wait(&router, |r| counted(r, "panicked") == 1));
    trade(&router, &mut spec, 1, 30, 1_000_000, |q| q - q / 100, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "panicked") == 2));
    assert_eq!(verdict(&router), "nodata");
    assert!(total(&router, "selfcheck_unlooked_total") >= 2);
    router.stop();
}

/// **A module that panics opening a pool on the check's thread does not
/// stop the router**: a curve no request opened, kept and traded, is
/// looked at from its trade's coin, and the look opens it with the
/// module's code. Each trade is counted `panicked` and nothing is handed
/// to the writer, the venue's verdict not moved, the next trade looked at
/// too.
///
/// Red where the look is let panic: the process aborts.
#[test]
fn a_module_that_panics_opening_a_pool_is_counted_and_the_router_runs_on() {
    let spec = spec(30);
    let coin = address("fills curve coin");
    let mut node = Chain::new();
    node.put(coin, Mint::spl(6).account());
    let modules = vec![
        Module::new(&FRAGILE_OPENING),
        Module::new(&KIT_VAULTS),
        Module::new(&dad_testkit::KIT_WALK),
    ];
    let router = router_with(modules, &spec, &node, |_| {});
    let states = curve_states(coin);
    let name = dad_testkit::KIT_CURVE.info().name;
    for n in 1..=3u32 {
        curve_trade(&router, &states, n);
        assert!(
            wait(&router, |r| counted_of(r, name, "panicked") == i64::from(n)),
            "trade {n}: {}",
            counted_of(&router, name, "panicked")
        );
    }
    assert_eq!(counted_of(&router, name, "not_kept"), 0);
    assert_eq!(total(&router, "selfcheck_opened_total"), 0);
    assert!(router.ready().red_pass.is_empty());
    router.stop();
}

/// **A module that panics saying the pair of the pool a trade found does
/// not stop the router**: the state before a proven trade is the pool as
/// the module opened it, and its pair is what the trade's balances are
/// read on. The trade is counted `panicked`, the venue's verdict not
/// moved; a trade with no state before proven, whose pool is not asked,
/// is counted as it is.
///
/// Red where the pair is asked outside the guard: the process aborts.
#[test]
fn a_module_that_panics_saying_a_pair_is_counted_and_the_router_runs_on() {
    let mut spec = spec(30);
    let modules = vec![
        Module::new(&dad_testkit::KIT_CURVE),
        Module::new(&FRAGILE_PAIR),
        Module::new(&dad_testkit::KIT_WALK),
    ];
    let router = router_of(modules, &spec, |_| {});
    warm(&router, &mut spec);
    assert_eq!(counted(&router, "panicked"), 0);
    trade(&router, &mut spec, 1, 30, 50_000_000, |q| q - q / 100, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "panicked") == 1));
    trade(&router, &mut spec, 2, 40, 50_000_000, |q| q, true);
    slots(&router, 34, 43);
    assert!(wait(&router, |r| counted(r, "panicked") == 2));
    assert_eq!(counted(&router, "breach"), 0);
    assert_eq!(verdict(&router), "nodata");
    router.stop();
}

/// The pool of these tests turned round: an atom of the coin worth about
/// a thousand of wrapped SOL.
fn steep() -> VaultsSpec {
    VaultsSpec::new(
        address("fills pool"),
        coin(),
        WRAPPED_SOL_MINT,
        [1 << 30, 1 << 40],
    )
    .fee(30)
}

/// **A fill of `spec`'s steep pool that only its input's side tells from
/// the module's quote**: the coin the module asks for an output pinned,
/// and that output. To the atom where its output is judged pinned; where
/// its input is, the module pays more for it, by most of an atom of the
/// coin: past the bar.
fn one_sided(spec: &VaultsSpec) -> (u64, u64) {
    let chain = chain_of(spec);
    let pool = KIT_VAULTS.open(&spec.candidate(), &chain).expect("opens");
    let out = 59_500;
    let amount = pool
        .quote(&Query {
            accounts: &chain,
            clock: &dad_testkit::CLOCK,
            input: coin(),
            amount: out,
            mode: Mode::ExactOut,
            walk: Walk::WIDEST,
        })
        .expect("asks")
        .amount;
    let more = pays(spec, amount);
    assert!(more > out + out / 100, "{amount} pays {more}, not {out}");
    (amount, out)
}

/// **A fill read from balances is judged on the side its call states**:
/// the module's lists are all that say the side of a swap no decoder
/// reads. A fill only its input's side tells from the quote
/// ([`one_sided`]) is past the bar where the lists say its call pins its
/// input: red. Where they say the same call pins its output it is exact,
/// and stays so joined to an exact-in build of ours: what the
/// instruction states is not overridden by the build.
///
/// Red where the fill does not take its call's side (judged on the side
/// it matches: exact, no breach), or where the build's side replaces
/// the stated one (a breach on the second pool).
#[test]
fn a_fill_read_from_balances_is_judged_on_the_side_its_call_states() {
    const NONE: crate::SwapCalls = crate::SwapCalls {
        exact_in: &[],
        exact_out: &[],
        by_byte: &[],
        named: &[],
        stops: &[],
        unquoted: &[],
        surcharged: &[],
        unquoted_routes: &[],
        partner: None,
        shared: &[],
        waived: &[],
    };
    let kit_with = |calls| {
        vec![
            Module::new(&dad_testkit::KIT_CURVE),
            Module::new(&KIT_VAULTS).swap_calls(calls),
            Module::new(&dad_testkit::KIT_WALK),
        ]
    };
    // The swap's first byte, said to pin its input.
    let mut spec = steep();
    let pins_input = crate::SwapCalls {
        exact_in: &[&[0]],
        ..NONE
    };
    let router = router_of(kit_with(pins_input), &spec, |_| {});
    warm(&router, &mut spec);
    let (amount, out) = one_sided(&spec);
    trade(&router, &mut spec, 1, 30, amount, |_| out, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "breach") == 1));
    assert_eq!(counted(&router, "exact"), 0);
    assert_eq!(verdict(&router), "red");
    router.stop();
    // The same byte, said to pin its output, in a build of ours.
    let mut spec = steep();
    let pins_output = crate::SwapCalls {
        exact_out: &[&[0]],
        ..NONE
    };
    let router = router_of(kit_with(pins_output), &spec, |_| {});
    warm(&router, &mut spec);
    let (amount, out) = one_sided(&spec);
    router.ctx.tasks.selfcheck.authored(
        &built(&spec),
        &routes(&spec, amount, out),
        Mode::ExactIn,
        false,
        25,
    );
    trade(&router, &mut spec, 1, 30, amount, |_| out, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| total(r, "ledger_joined_total") == 1));
    assert!(wait(&router, |r| counted(r, "exact") == 1));
    assert_eq!(counted(&router, "breach"), 0);
    assert_eq!(verdict(&router), "green");
    router.stop();
}

/// **A fill read from balances is judged on the side its call says in a
/// byte past its first ones** (a mode, or a flag of which amount is the
/// input): the module's word on where the byte is and what its values
/// pin. A fill only its input's side tells from the quote
/// ([`one_sided`]) is past the bar where the byte the call carries is
/// the value of the input pinned: red; exact where the same byte is the
/// value of the output pinned.
///
/// Red where the byte is not read (judged on the side the fill matches:
/// exact, no breach), or read as one side whatever it says.
#[test]
fn a_fill_read_from_balances_is_judged_on_the_side_its_calls_byte_says() {
    let kit_with = |calls| {
        vec![
            Module::new(&dad_testkit::KIT_CURVE),
            Module::new(&KIT_VAULTS).swap_calls(calls),
            Module::new(&dad_testkit::KIT_WALK),
        ]
    };
    // The kit's swap carries 1 in its second byte.
    const ONE_PINS_INPUT: &[crate::SideByte] = &[crate::SideByte {
        call: &[0],
        at: 1,
        exact_in: 1,
        exact_out: 0,
        partial: None,
    }];
    const ONE_PINS_OUTPUT: &[crate::SideByte] = &[crate::SideByte {
        exact_in: 0,
        exact_out: 1,
        ..ONE_PINS_INPUT[0]
    }];
    let said = |by_byte| crate::SwapCalls {
        by_byte,
        ..crate::SwapCalls::default()
    };
    for (calls, outcome, green) in [
        (said(ONE_PINS_INPUT), "breach", "red"),
        (said(ONE_PINS_OUTPUT), "exact", "green"),
    ] {
        let mut spec = steep();
        let router = router_of(kit_with(calls), &spec, |_| {});
        warm(&router, &mut spec);
        let (amount, out) = one_sided(&spec);
        trade(&router, &mut spec, 1, 30, amount, |_| out, true);
        slots(&router, 24, 33);
        assert!(
            wait(&router, |r| counted(r, outcome) == 1),
            "{outcome}: exact {}, breach {}",
            counted(&router, "exact"),
            counted(&router, "breach")
        );
        assert_eq!(counted(&router, "exact") + counted(&router, "breach"), 1);
        assert_eq!(verdict(&router), green);
        router.stop();
    }
}

/// **A fill short of the amount its swap named is not judged**: the kit's
/// swap, said to pin its input, names 256 in its first eight bytes; a
/// trade of 100 of the coin moved less (a swap stopped at its price limit,
/// or paid part back), and is counted `short`, though what it paid would
/// be a breach; one of 50,000,000 is judged.
#[test]
fn a_fill_short_of_the_amount_its_swap_named_is_not_judged() {
    let calls = crate::SwapCalls {
        exact_in: &[&[0]],
        named: &[crate::Named { call: &[0], at: 0 }],
        ..crate::SwapCalls::default()
    };
    let kit = vec![
        Module::new(&dad_testkit::KIT_CURVE),
        Module::new(&KIT_VAULTS).swap_calls(calls),
        Module::new(&dad_testkit::KIT_WALK),
    ];
    let mut spec = spec(30);
    let router = router_of(kit, &spec, |_| {});
    warm(&router, &mut spec);
    trade(&router, &mut spec, 1, 30, 100, |_| 1, true);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "short") == 1));
    assert_eq!(counted(&router, "breach"), 0);
    trade(&router, &mut spec, 2, 40, 50_000_000, |q| q, true);
    slots(&router, 34, 43);
    assert!(wait(&router, |r| counted(r, "exact") == 1));
    assert_eq!(verdict(&router), "green");
    router.stop();
}

/// **A swap's call is the venue's call that names the pool, under the
/// top-level instruction that ran it**: a pool a route's second
/// top-level instruction names, through the venue's call under it, reads
/// the sysvar with that place, and the venue's call is the one handed
/// over, not the route's; a transaction whose signers the source did not
/// say, or that names the pool nowhere, gives none.
///
/// Red where the place is the call's own, or the first instruction's, or
/// the route's call is taken for the swap.
#[test]
fn a_swaps_instructions_sysvar_has_the_top_level_instruction_that_ran_it() {
    let pool = address("caller-priced pool");
    let keys = vec![
        address("payer"),
        pool,
        address("budget program"),
        address("route program"),
        address("venue program"),
    ];
    let ix = |program: u8, accounts: Vec<u8>, outer: u16, inner: Option<u16>| IxSeen {
        program,
        accounts,
        data: vec![1],
        outer,
        inner,
        stack_height: None,
    };
    let tx = TxSeen {
        signature: [4; 64],
        slot: 30,
        index: 0,
        ok: true,
        keys,
        writable: vec![true, true, false, false, false],
        signers: Some(1),
        instructions: vec![
            ix(2, vec![], 0, None),
            ix(3, vec![0, 1, 4], 1, None),
            ix(4, vec![1, 0], 1, Some(0)),
        ],
        balances: Vec::new(),
    };
    let venue = address("venue program");
    let call = dad_selfcheck::call_seen(&tx, &venue, &pool).expect("a call");
    assert_eq!(
        Some(call.instructions),
        dad_selfcheck::instructions_sysvar(&tx, 1)
    );
    assert_eq!(call.accounts, vec![(pool, false), (address("payer"), true)]);
    let unsigned = TxSeen {
        signers: None,
        ..tx.clone()
    };
    assert_eq!(dad_selfcheck::call_seen(&unsigned, &venue, &pool), None);
    assert_eq!(
        dad_selfcheck::call_seen(&tx, &venue, &address("another pool")),
        None
    );
}

/// The kit's vaults on an account of two pairs: the first of another coin
/// against wrapped SOL, whose vaults the account does not name; the second
/// the kit's own.
struct SecondOfTwo;

static SECOND_OF_TWO: SecondOfTwo = SecondOfTwo;

/// The coin of the first pair, which nothing trades.
fn other_coin() -> Address {
    USD
}

/// The first pair: the kit's pool, its base called the other coin.
struct FirstOfTwo(Arc<dyn dad_venue::Pool>);

impl Venue for SecondOfTwo {
    fn info(&self) -> &'static dad_venue::Info {
        KIT_VAULTS.info()
    }

    fn names(&self, role: dad_venue::Role, data: &[u8]) -> Option<dad_venue::Named> {
        self.names_pair(role, data, 0)
    }

    fn pairs(&self, _data: &[u8]) -> u16 {
        2
    }

    fn names_pair(
        &self,
        role: dad_venue::Role,
        data: &[u8],
        pair: u16,
    ) -> Option<dad_venue::Named> {
        let named = KIT_VAULTS.names(role, data)?;
        Some(match pair {
            0 => dad_venue::Named {
                mints: [other_coin(), named.mints[1]],
                vaults: [None, None],
            },
            _ => named,
        })
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        KIT_VAULTS.swaps()
    }

    fn open(
        &self,
        at: &dad_venue::Candidate,
        accounts: &dyn Accounts,
    ) -> Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
        let pool = KIT_VAULTS.open(at, accounts)?;
        Ok(match at.pair {
            0 => Arc::new(FirstOfTwo(pool)),
            _ => pool,
        })
    }

    fn row(&self) -> dad_venue::Row {
        KIT_VAULTS.row()
    }
}

impl dad_venue::Pool for FirstOfTwo {
    fn info(&self) -> &'static dad_venue::Info {
        self.0.info()
    }

    fn key(&self) -> Address {
        self.0.key()
    }

    fn pair(&self) -> dad_venue::Pair {
        let mut pair = self.0.pair();
        pair.base.mint = other_coin();
        pair
    }

    fn reads(&self, _: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.0.reads(&WRAPPED_SOL_MINT, walk, accounts)
    }

    fn quote(&self, q: &Query<'_>) -> Result<dad_venue::Quoted, dad_venue::Refusal> {
        self.0.quote(q)
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, dad_venue::Refusal> {
        self.0.at_spot(q)
    }

    fn leg(
        &self,
        req: &dad_venue::LegReq,
        accounts: &dyn Accounts,
        clock: &dad_venue::Clock,
    ) -> Result<dad_venue::Leg, dad_venue::Decline> {
        self.0.leg(req, accounts, clock)
    }
}

/// **A trade of a pool's second pair is judged on that pair**, where the
/// transaction shows the first's two mints too: the mints its swap moved
/// say which, and the vaults are that pair's.
///
/// Red (the pair told by the balances shown alone): `no_fill`.
#[test]
fn a_trade_of_a_pools_second_pair_is_judged_on_it() {
    let mut spec = spec(30);
    let modules = vec![
        Module::new(&dad_testkit::KIT_CURVE),
        Module::new(&SECOND_OF_TWO),
        Module::new(&dad_testkit::KIT_WALK),
    ];
    let router = router_of(modules, &spec, |_| {});
    warm(&router, &mut spec);
    let amount = 50_000_000;
    let out = pays(&spec, amount);
    let (base_vault, quote_vault) = (spec.state.base_vault, spec.state.quote_vault);
    let paid = trade_seen(
        &router,
        &mut spec,
        1,
        30,
        amount,
        |q| q,
        true,
        None,
        |tx| {
            // The payer holds the other coin, and the swap's two transfers.
            let account = |mint: Address| address(&format!("fills payer {mint}"));
            let other = BalanceWrite {
                account: account(other_coin()),
                mint: other_coin(),
                amount: 7,
                before: Some(7),
                ..tx.balances[0]
            };
            tx.balances.push(other);
            let first = tx.keys.len() as u8;
            tx.keys.extend([account(coin()), account(WRAPPED_SOL_MINT)]);
            tx.writable.resize(tx.keys.len(), true);
            let at = |key: Address| tx.keys.iter().position(|k| *k == key).unwrap() as u8;
            let transfer = |inner: u16, from: u8, to: u8, owner: u8, atoms: u64| IxSeen {
                program: at(TOKEN_PROGRAM),
                accounts: vec![from, to, owner],
                data: [&[3][..], &atoms.to_le_bytes()].concat(),
                outer: 0,
                inner: Some(inner),
                stack_height: Some(2),
            };
            let moves = [
                transfer(0, first, at(base_vault), 0, amount),
                transfer(1, at(quote_vault), first + 1, 3, out),
            ];
            tx.instructions.truncate(1);
            tx.instructions.extend(moves);
        },
    );
    assert_eq!(paid, out);
    slots(&router, 24, 33);
    assert!(wait(&router, |r| counted(r, "exact")
        + counted(r, "no_fill")
        == 1));
    assert_eq!(counted(&router, "exact"), 1);
    router.stop();
}

/// The kit's vaults, their swaps told by the last byte of their data.
struct LastByte;

static LAST_BYTE: LastByte = LastByte;

/// The byte a swap of [`LastByte`] ends with.
const TAG: u8 = 0xee;

impl Venue for LastByte {
    fn info(&self) -> &'static dad_venue::Info {
        KIT_VAULTS.info()
    }

    fn names(&self, role: dad_venue::Role, data: &[u8]) -> Option<dad_venue::Named> {
        KIT_VAULTS.names(role, data)
    }

    fn is_swap(&self, data: &[u8]) -> bool {
        data.last() == Some(&TAG)
    }

    fn open(
        &self,
        at: &dad_venue::Candidate,
        accounts: &dyn Accounts,
    ) -> Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
        KIT_VAULTS.open(at, accounts)
    }

    fn row(&self) -> dad_venue::Row {
        KIT_VAULTS.row()
    }
}

/// **A swap told by the end of its data is judged**: its first bytes are
/// its caller's own, and its module states no swap by them. Its trades are
/// seen, and a fill of one judged, exact.
///
/// Red (a swap told by its first bytes alone): nothing seen, nothing judged.
#[test]
fn a_swap_told_by_the_end_of_its_data_is_judged() {
    let mut spec = spec(30);
    let modules = vec![
        Module::new(&dad_testkit::KIT_CURVE),
        Module::new(&LAST_BYTE),
        Module::new(&dad_testkit::KIT_WALK),
    ];
    let router = router_of(modules, &spec, |_| {});
    let trade = |spec: &mut VaultsSpec, n: u32, slot: u64| {
        let tagged = |tx: &mut TxSeen| tx.instructions[0].data = vec![n as u8, 9, 9, TAG];
        trade_seen(&router, spec, n, slot, 1_000_000, |q| q, true, None, tagged);
        slots(&router, slot - 6, slot + 3);
    };
    // The first's state before was read at the start: seen, not proven.
    trade(&mut spec, 0, 20);
    assert!(wait(&router, |r| counted(r, "unproven") == 1));
    trade(&mut spec, 1, 30);
    assert!(wait(&router, |r| counted(r, "exact") == 1));
    router.stop();
}

/// **A trade told late is not judged**: the feed gives the accounts in time,
/// each as its slot left it, and no transaction for 15 slots, then all of
/// them at once. Two trades of the slot 30 moved the pool, and the second is
/// told first: the state before it is the one the first found. It is counted
/// `late`, and the venue stays as it was. Trades told in time are judged as
/// ever: one exact, and one short, which holds the venue out.
///
/// Red (judged as it comes): past the bar, a sound venue held out.
#[test]
fn a_trade_told_after_the_head_passed_it_is_not_judged() {
    let mut spec = spec(30);
    let router = router_of(kit(), &spec, |_| {});
    warm(&router, &mut spec);
    let mut trades: Vec<TxSeen> = Vec::new();
    for n in [1, 2] {
        let (writes, tx, _) = swapped(&mut spec, n, 30, 5_000_000_000, |q| q, None, |_| {});
        trades.push(tx);
        if n == 2 {
            let mut queue = router.ctx.queue.lock().unwrap();
            for write in writes {
                let _ = dad_source::Sink::push(&mut *queue, write);
            }
        }
    }
    slots(&router, 24, 45);
    assert!(wait(&router, |r| r.store().head() == 45));
    let looked = |r: &Router| {
        let of = [
            "late",
            "breach",
            "within",
            "exact",
            "other_writer",
            "not_kept",
        ];
        of.map(|outcome| counted(r, outcome))
    };
    for (told, tx) in trades.into_iter().rev().enumerate() {
        let mut queue = router.ctx.queue.lock().unwrap();
        let _ = dad_source::Sink::push(&mut *queue, Event::Transaction(tx));
        drop(queue);
        let all = |r: &Router| looked(r).iter().sum::<i64>() == told as i64 + 1;
        assert!(wait(&router, all), "{:?}", looked(&router));
    }
    assert_eq!(looked(&router), [2, 0, 0, 0, 0, 0]);
    assert_eq!(verdict(&router), "nodata");
    assert!(!held_out(&router));

    // The first in time finds a state the late ones published again.
    trade(&router, &mut spec, 3, 47, 50_000_000, |q| q, true);
    trade(&router, &mut spec, 4, 48, 50_000_000, |q| q, true);
    slots(&router, 46, 52);
    turns(&router, "green");
    trade(&router, &mut spec, 5, 54, 50_000_000, |q| q - q / 100, true);
    slots(&router, 53, 60);
    turns(&router, "red");
    assert!(held_out(&router));
    router.stop();
}
